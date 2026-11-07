//! `peri agents`: the AI agents in your sessions, those that finished lately and those
//! running elsewhere on the machine, with a live look at the selected one's screen.

mod preview;
mod view;

use std::cmp::Reverse;
use std::collections::HashMap;
use std::io::{self, IsTerminal, Write};
use std::path::Path;
use std::process::ExitCode;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::Result;
use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use perilune_client::{Connection, ExternalAgent, SessionAgent};
use perilune_config::{AgentsConfig, Config, Paths};
use perilune_prompt::Head;
use perilune_proto::{AgentRun, AgentState, AgentStatus, SessionId, SessionInfo};
use ratatui::DefaultTerminal;
use ratatui::layout::Rect;
use ratatui::text::Line;
use ratatui::widgets::TableState;

use crate::sessions::current_session;
use view::{Model, Preview};

const REFRESH: Duration = Duration::from_secs(1);
const PEEK_EVERY: Duration = Duration::from_millis(500);
const PAGE: usize = 10;

pub struct InSession {
    pub session: SessionInfo,
    pub status: AgentStatus,
    pub branch: Option<String>,
}

pub struct Outside {
    pub agent: ExternalAgent,
    pub branch: Option<String>,
}

pub enum Entry {
    Session(InSession),
    Finished(AgentRun),
    Elsewhere(Outside),
}

pub struct Section {
    pub title: &'static str,
    pub entries: Vec<Entry>,
}

/// What an entry stands for, so it stays selected while the list changes around it.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Key {
    Session(SessionId),
    Finished(String, u64),
    Elsewhere(i32),
}

impl Entry {
    fn key(&self) -> Key {
        match self {
            Entry::Session(agent) => Key::Session(agent.session.id),
            Entry::Finished(run) => Key::Finished(run.session.clone(), run.ended_unix),
            Entry::Elsewhere(agent) => Key::Elsewhere(agent.agent.pid),
        }
    }
}

pub fn run(paths: &Paths, list: bool) -> Result<ExitCode> {
    let config = Config::load(paths)
        .map(|config| config.agents)
        .unwrap_or_default();
    if list || !io::stdout().is_terminal() {
        print_list(paths, &config)?;
        return Ok(ExitCode::SUCCESS);
    }
    let mut terminal = ratatui::init();
    let outcome = interact(&mut terminal, paths, &config);
    ratatui::restore();
    match outcome? {
        None => Ok(ExitCode::SUCCESS),
        Some(id) => crate::attach::attach_id(paths, id, false),
    }
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs())
}

fn branch_of(cwd: &str) -> Option<String> {
    let repo = perilune_prompt::find_repo(Path::new(cwd))?;
    match perilune_prompt::read_head(&repo.git_dir).ok()? {
        Head::Branch(name) | Head::Unborn(name) | Head::Detached(name) => Some(name),
    }
}

fn gather(paths: &Paths, config: &AgentsConfig) -> Vec<Section> {
    let mut branches: HashMap<String, Option<String>> = HashMap::new();
    let mut branch = |cwd: Option<&str>| {
        let cwd = cwd?;
        branches
            .entry(cwd.to_owned())
            .or_insert_with(|| branch_of(cwd))
            .clone()
    };
    let (mut needs, mut working, mut waiting) = (Vec::new(), Vec::new(), Vec::new());
    for SessionAgent { session, status } in perilune_client::in_sessions(paths).unwrap_or_default()
    {
        let agent = InSession {
            branch: branch(status.cwd.as_deref()),
            session,
            status,
        };
        match agent.status.state {
            AgentState::NeedsInput => needs.push(agent),
            AgentState::Working => working.push(agent),
            AgentState::Waiting => waiting.push(agent),
        }
    }
    // The agent that has waited longest for you comes first.
    needs.sort_by_key(|agent| agent.status.since_unix);
    working.sort_by_key(|agent| Reverse(agent.status.started_unix));
    waiting.sort_by_key(|agent| Reverse(agent.status.since_unix));
    let finished = perilune_client::history(paths, config.history_hours, now_unix());
    let elsewhere = perilune_client::elsewhere(config)
        .into_iter()
        .map(|agent| Outside {
            branch: branch(agent.cwd.as_deref().and_then(Path::to_str)),
            agent,
        })
        .collect::<Vec<_>>();
    let session = |agents: Vec<InSession>| agents.into_iter().map(Entry::Session).collect();
    vec![
        Section {
            title: "NEEDS YOU",
            entries: session(needs),
        },
        Section {
            title: "WORKING",
            entries: session(working),
        },
        Section {
            title: "WAITING",
            entries: session(waiting),
        },
        Section {
            title: "FINISHED",
            entries: finished.into_iter().map(Entry::Finished).collect(),
        },
        Section {
            title: "ELSEWHERE",
            entries: elsewhere.into_iter().map(Entry::Elsewhere).collect(),
        },
    ]
}

fn entries(sections: &[Section]) -> impl Iterator<Item = &Entry> {
    sections.iter().flat_map(|section| &section.entries)
}

fn print_list(paths: &Paths, config: &AgentsConfig) -> Result<()> {
    let sections = gather(paths, config);
    let now = now_unix();
    let mut out = io::stdout().lock();
    if entries(&sections).next().is_none() {
        writeln!(
            out,
            "No agents running, finished lately or found elsewhere."
        )?;
    }
    for section in sections
        .iter()
        .filter(|section| !section.entries.is_empty())
    {
        writeln!(out, "{}", section.title)?;
        for entry in &section.entries {
            let fields = view::fields(entry, now);
            let dir = match fields.branch {
                Some(branch) => format!("{} ({branch})", fields.dir),
                None => fields.dir,
            };
            writeln!(
                out,
                "  {} {:<9} {:<36} {:<14} {:<40} {}",
                fields.glyph, fields.program, fields.task, fields.place, dir, fields.time
            )?;
        }
    }
    Ok(())
}

/// Runs the list until it is closed, or until an agent is chosen to attach to here.
fn interact(
    terminal: &mut DefaultTerminal,
    paths: &Paths,
    config: &AgentsConfig,
) -> Result<Option<SessionId>> {
    let mut sections = gather(paths, config);
    let mut refreshed = Instant::now();
    let mut selected = 0;
    let mut chosen: Option<Key> = None;
    let mut table = TableState::default();
    let mut preview: Option<Preview> = None;
    let mut previewed: Option<(Key, Instant)> = None;
    let mut status = String::from("Agents that need you are listed first.");
    loop {
        if refreshed.elapsed() >= REFRESH {
            sections = gather(paths, config);
            refreshed = Instant::now();
            if let Some(index) = chosen
                .as_ref()
                .and_then(|key| entries(&sections).position(|entry| entry.key() == *key))
            {
                selected = index;
            }
        }
        let count = entries(&sections).count();
        selected = selected.min(count.saturating_sub(1));
        let entry = entries(&sections).nth(selected);
        chosen = entry.map(Entry::key);
        let size = terminal.size()?;
        let height = view::preview_height(Rect::new(0, 0, size.width, size.height));
        let stale = match (&previewed, &chosen) {
            (Some((key, at)), Some(now)) => {
                key != now || matches!(entry, Some(Entry::Session(_))) && at.elapsed() >= PEEK_EVERY
            }
            _ => true,
        };
        if stale {
            preview = entry
                .zip(height)
                .map(|(entry, height)| preview_of(paths, entry, height));
            previewed = chosen.clone().map(|key| (key, Instant::now()));
        }
        let model = Model {
            sections: &sections,
            selected,
            preview: preview.as_ref(),
            status: &status,
            now_unix: now_unix(),
        };
        terminal.draw(|frame| view::draw(frame, &model, &mut table))?;
        if !event::poll(Duration::from_millis(150))? {
            continue;
        }
        let Event::Key(key) = event::read()? else {
            continue;
        };
        if key.kind != KeyEventKind::Press {
            continue;
        }
        let last = count.saturating_sub(1);
        match key.code {
            KeyCode::Char('q') | KeyCode::Esc => return Ok(None),
            KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                return Ok(None);
            }
            KeyCode::Up | KeyCode::Char('k') => selected = selected.saturating_sub(1),
            KeyCode::Down | KeyCode::Char('j') => selected = (selected + 1).min(last),
            KeyCode::PageUp => selected = selected.saturating_sub(PAGE),
            KeyCode::PageDown => selected = (selected + PAGE).min(last),
            KeyCode::Home => selected = 0,
            KeyCode::End => selected = last,
            KeyCode::Char('r') => refreshed = Instant::now() - REFRESH,
            KeyCode::Enter => match entry.map(|entry| open(paths, entry)) {
                Some(Opened::Attach(id)) => return Ok(Some(id)),
                Some(Opened::Note(note)) => status = note,
                None => {}
            },
            _ => {}
        }
    }
}

fn preview_of(paths: &Paths, entry: &Entry, height: usize) -> Preview {
    let now = now_unix();
    let note = |lines: Vec<String>| lines.into_iter().map(Line::from).collect();
    match entry {
        Entry::Session(agent) => {
            let title = format!("{} · {}", agent.session.label(), agent.status.program);
            let lines = match Connection::open(paths, agent.session.id).and_then(|mut c| c.peek()) {
                Ok((size, snapshot)) => preview::render(&snapshot, size, height),
                Err(err) => note(vec![format!("No preview: {err}")]),
            };
            Preview { title, lines }
        }
        Entry::Finished(run) => {
            let mut lines = run.last_lines.clone();
            lines.push(String::new());
            lines.push(match run.exit_code {
                Some(code) => format!(
                    "Ended {} ago with status {code}",
                    view::ago(now, run.ended_unix)
                ),
                None => format!("Ended {} ago", view::ago(now, run.ended_unix)),
            });
            Preview {
                title: format!("{} · finished", run.program),
                lines: note(lines),
            }
        }
        Entry::Elsewhere(agent) => {
            let app = agent.agent.app.as_deref().unwrap_or("another app");
            Preview {
                title: format!("{} · in {app}", agent.agent.program),
                lines: note(vec![
                    format!("Running in {app}, process {}.", agent.agent.pid),
                    format!("Started {} ago.", view::ago(now, agent.agent.started_unix)),
                    String::new(),
                    format!("Perilune can only show its own sessions; switch to {app} to see it."),
                ]),
            }
        }
    }
}

enum Opened {
    Note(String),
    Attach(SessionId),
}

fn open(paths: &Paths, entry: &Entry) -> Opened {
    match entry {
        Entry::Session(agent) => show(agent.session.id, &agent.session.label()),
        Entry::Finished(run) => match run.session.parse::<SessionId>() {
            Ok(id) if paths.socket_path(id.as_str()).exists() => {
                show(id, run.session_name.as_deref().unwrap_or(&run.session))
            }
            _ => Opened::Note("That session has ended.".to_owned()),
        },
        Entry::Elsewhere(agent) => Opened::Note(format!(
            "{} runs in {}; switch to it there.",
            agent.agent.program,
            agent.agent.app.as_deref().unwrap_or("another app")
        )),
    }
}

/// Inside Perilune the app opens the session in a tab; anywhere else it is attached here.
fn show(id: SessionId, label: &str) -> Opened {
    if current_session() == Some(id) {
        return Opened::Note("That agent runs in this session.".to_owned());
    }
    if std::env::var("TERM_PROGRAM").is_ok_and(|program| program == "Perilune") {
        let mut out = io::stdout();
        let asked = write!(out, "\x1b]5379;open;{id}\x1b\\").and_then(|()| out.flush());
        return Opened::Note(match asked {
            Ok(()) => format!("Opening {label} in Perilune."),
            Err(err) => format!("Could not ask Perilune to open {label}: {err}"),
        });
    }
    Opened::Attach(id)
}
