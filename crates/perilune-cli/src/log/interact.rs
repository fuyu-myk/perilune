//! The loop of `peri log`: reading history as it is needed, and what keys and the mouse
//! do to it.

use std::io;
use std::path::Path;
use std::time::{Duration, Instant};

use anyhow::Result;
use crossterm::event::{
    self, DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
    Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::DefaultTerminal;

use super::actions;
use super::state::{Item, Log};
use super::view::{self, Hits, Mode};

const POLL: Duration = Duration::from_millis(250);
const PAGE: isize = 15;
const WHEEL: isize = 3;
const DOUBLE_CLICK: Duration = Duration::from_millis(400);
const MAX_NAME: usize = 200;

/// Mouse reporting and bracketed paste while the view is up, turned off however it ends.
struct Modes;

impl Modes {
    fn start() -> io::Result<Self> {
        crossterm::execute!(io::stdout(), EnableMouseCapture, EnableBracketedPaste)?;
        Ok(Self)
    }
}

impl Drop for Modes {
    fn drop(&mut self) {
        if let Err(err) =
            crossterm::execute!(io::stdout(), DisableBracketedPaste, DisableMouseCapture)
        {
            eprintln!("peri: could not turn off mouse reporting: {err}");
        }
    }
}

/// What the loop does after an event.
enum Next {
    Stay,
    Quit,
    /// Hand the terminal to an editor for a file of the work tree.
    Edit(String),
}

struct Session {
    mode: Mode,
    hits: Hits,
    last_click: Option<(usize, Instant)>,
}

pub fn interact(terminal: &mut DefaultTerminal, log: &mut Log, root: &Path) -> Result<()> {
    let mut modes = Some(Modes::start()?);
    let mut session = Session {
        mode: Mode::Browse,
        hits: Hits::default(),
        last_click: None,
    };
    loop {
        if log.wants_more()
            && let Err(err) = log.read_more()
        {
            log.status = format!("Could not read more history: {err:#}");
        }
        terminal.draw(|frame| session.hits = view::draw(frame, log, &session.mode))?;
        if !event::poll(POLL)? {
            continue;
        }
        match on_event(log, &mut session, &event::read()?) {
            Next::Stay => {}
            Next::Quit => return Ok(()),
            Next::Edit(path) => {
                // The editor gets the terminal as it was, then the view takes it back.
                drop(modes.take());
                ratatui::restore();
                let edited = actions::edit(root, &path);
                *terminal = ratatui::init();
                modes = Some(Modes::start()?);
                log.status = match edited {
                    Ok(()) => format!("Back from {path}."),
                    Err(err) => format!("{err:#}"),
                };
            }
        }
    }
}

fn on_event(log: &mut Log, session: &mut Session, event: &Event) -> Next {
    match event {
        Event::Paste(text) => {
            if let Mode::Name { text: name, .. } = &mut session.mode {
                push_name(name, text);
            }
            Next::Stay
        }
        Event::Key(key) if key.kind == KeyEventKind::Press => on_key(log, session, key),
        Event::Mouse(mouse) => on_mouse(log, session, mouse),
        _ => Next::Stay,
    }
}

fn push_name(name: &mut String, text: &str) {
    for c in text.chars().filter(|c| !c.is_control()) {
        if name.chars().count() < MAX_NAME {
            name.push(c);
        }
    }
}

fn on_key(log: &mut Log, session: &mut Session, key: &KeyEvent) -> Next {
    if key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL) {
        return Next::Quit;
    }
    match std::mem::replace(&mut session.mode, Mode::Browse) {
        Mode::Name { commit, mut text } => {
            match key.code {
                KeyCode::Enter => {
                    match log.commits.get(commit).map(|at| actions::branch(&text, at)) {
                        Some(Ok((question, op))) => session.mode = Mode::Confirm { question, op },
                        Some(Err(err)) => {
                            log.status = err.to_string();
                            session.mode = Mode::Name { commit, text };
                        }
                        None => {}
                    }
                }
                KeyCode::Esc => log.status = "No branch made.".into(),
                KeyCode::Backspace => {
                    text.pop();
                    session.mode = Mode::Name { commit, text };
                }
                KeyCode::Char(c) => {
                    push_name(&mut text, &c.to_string());
                    session.mode = Mode::Name { commit, text };
                }
                _ => session.mode = Mode::Name { commit, text },
            }
            Next::Stay
        }
        Mode::Confirm { question, op } => {
            match key.code {
                // Only a deliberate yes: Enter is too easily pressed by habit.
                KeyCode::Char('y' | 'Y') => change(log, &op),
                KeyCode::Char('n' | 'N') | KeyCode::Esc => log.status = "Left as it was.".into(),
                _ => session.mode = Mode::Confirm { question, op },
            }
            Next::Stay
        }
        Mode::Browse if log.open.is_some() => {
            on_open_key(log, key.code);
            Next::Stay
        }
        Mode::Browse => on_list_key(log, session, key.code),
    }
}

fn on_open_key(log: &mut Log, code: KeyCode) {
    let Some(open) = log.open.as_mut() else {
        return;
    };
    match code {
        KeyCode::Esc | KeyCode::Char('q' | 'h') | KeyCode::Left => log.open = None,
        KeyCode::Up | KeyCode::Char('k') => open.scroll_by(-1),
        KeyCode::Down | KeyCode::Char('j') => open.scroll_by(1),
        KeyCode::PageUp => open.scroll_by(-open.page()),
        KeyCode::PageDown | KeyCode::Char(' ') => open.scroll_by(open.page()),
        KeyCode::Home | KeyCode::Char('g') => open.scroll = 0,
        KeyCode::End | KeyCode::Char('G') => open.scroll_by(isize::MAX / 2),
        _ => {}
    }
}

fn on_list_key(log: &mut Log, session: &mut Session, code: KeyCode) -> Next {
    match code {
        KeyCode::Char('q') | KeyCode::Esc => return Next::Quit,
        KeyCode::Up | KeyCode::Char('k') => log.move_by(-1),
        KeyCode::Down | KeyCode::Char('j') => log.move_by(1),
        KeyCode::PageUp => log.move_by(-PAGE),
        KeyCode::PageDown => log.move_by(PAGE),
        KeyCode::Home | KeyCode::Char('g') => log.select(0),
        KeyCode::End | KeyCode::Char('G') => log.select(usize::MAX),
        KeyCode::Enter | KeyCode::Char(' ') | KeyCode::Right | KeyCode::Char('l') => open(log),
        KeyCode::Left | KeyCode::Char('h') => fold(log),
        KeyCode::Char('r') => match log.reload() {
            Ok(()) => log.status = "Read again.".into(),
            Err(err) => log.status = format!("{err:#}"),
        },
        KeyCode::Char(key) => return act(log, session, key),
        _ => {}
    }
    Next::Stay
}

/// Expands a commit, or opens the selected file's change.
fn open(log: &mut Log) {
    match log.item() {
        Some(Item::Commit(at)) => log.toggle(at),
        Some(Item::File(commit, file)) => log.open_file(commit, file),
        _ => {}
    }
}

/// Folds the commit the selection is in, landing on the commit.
fn fold(log: &mut Log) {
    if let Some(item) = log.item() {
        let at = item.commit();
        if log.is_expanded(at) {
            log.toggle(at);
        }
    }
}

fn act(log: &mut Log, session: &mut Session, key: char) -> Next {
    let Some((at, commit)) = log
        .item()
        .map(Item::commit)
        .and_then(|at| Some((at, log.commits.get(at)?.clone())))
    else {
        return Next::Stay;
    };
    let ask = |(question, op)| Mode::Confirm { question, op };
    match key {
        'c' => session.mode = ask(actions::checkout(&commit)),
        'p' => session.mode = ask(actions::cherry_pick(&commit)),
        'v' => session.mode = ask(actions::revert(&commit)),
        'b' => {
            session.mode = Mode::Name {
                commit: at,
                text: String::new(),
            };
        }
        'y' => {
            log.status = match actions::copy(&commit.hash) {
                Ok(()) => format!("Copied {}.", commit.hash),
                Err(err) => format!("Could not copy: {err}"),
            };
        }
        'e' => {
            if let Some(Item::File(commit, file)) = log.item()
                && let Some(changed) = log.file(commit, file)
            {
                return Next::Edit(changed.path.clone());
            }
            log.status = "Choose a file to open it.".into();
        }
        _ => {}
    }
    Next::Stay
}

/// Runs a confirmed change and reads the history again to show it.
fn change(log: &mut Log, op: &actions::Op) {
    match actions::run(&log.repo, op) {
        Ok(said) => {
            log.status = said;
            if let Err(err) = log.reload() {
                log.status = format!("{}; then could not read the history: {err:#}", log.status);
            }
        }
        Err(err) => log.status = format!("{err:#}"),
    }
}

fn on_mouse(log: &mut Log, session: &mut Session, mouse: &MouseEvent) -> Next {
    let (x, y) = (mouse.column, mouse.row);
    match mouse.kind {
        MouseEventKind::ScrollUp => match log.open.as_mut() {
            Some(open) => open.scroll_by(-WHEEL),
            None => log.move_by(-WHEEL),
        },
        MouseEventKind::ScrollDown => match log.open.as_mut() {
            Some(open) => open.scroll_by(WHEEL),
            None => log.move_by(WHEEL),
        },
        MouseEventKind::Down(MouseButton::Left) => click(log, session, x, y),
        _ => {}
    }
    Next::Stay
}

fn click(log: &mut Log, session: &mut Session, x: u16, y: u16) {
    let at = |rect: ratatui::layout::Rect| rect.contains((x, y).into());
    if let Some((_, yes)) = session.hits.answers.iter().find(|(rect, _)| at(*rect)) {
        if let Mode::Confirm { op, .. } = std::mem::replace(&mut session.mode, Mode::Browse) {
            if *yes {
                change(log, &op);
            } else {
                log.status = "Left as it was.".into();
            }
        }
        return;
    }
    if session.hits.back.is_some_and(at) {
        log.open = None;
        return;
    }
    if !matches!(session.mode, Mode::Browse) || log.open.is_some() {
        return;
    }
    let Some(&(_, index)) = session.hits.items.iter().find(|(rect, _)| at(*rect)) else {
        return;
    };
    let now = Instant::now();
    let again = session
        .last_click
        .is_some_and(|(last, when)| last == index && now.duration_since(when) <= DOUBLE_CLICK);
    log.select(index);
    if again {
        session.last_click = None;
        open(log);
    } else {
        session.last_click = Some((index, now));
    }
}
