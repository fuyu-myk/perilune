//! `peri agents`: the AI agents in your sessions, those that finished lately and those
//! running elsewhere on the machine, with a live look at the selected one's screen.

mod panel;
mod preview;
mod view;
mod wrap;

use std::collections::HashMap;
use std::io::{self, IsTerminal, Write};
use std::path::Path;
use std::process::ExitCode;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::Result;
use crossterm::event::{self, DisableMouseCapture, EnableMouseCapture};
use perilune_client::{Board, Connection, ExternalAgent, SessionAgent};
use perilune_config::{AgentsConfig, Config, Paths};
use perilune_prompt::Head;
use perilune_proto::{AgentRun, AgentState, AgentStatus, SessionId, SessionInfo};
use ratatui::DefaultTerminal;
use ratatui::layout::Rect;
use ratatui::text::Line;

use crate::sessions::current_session;
use panel::{Command, Panel};
use view::{Hits, Model, Preview};

const REFRESH: Duration = Duration::from_secs(1);
const PEEK_EVERY: Duration = Duration::from_millis(500);
/// Half a working agent's pulse.
const PULSE: Duration = Duration::from_millis(600);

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
    announce();
    let mut terminal = ratatui::init();
    let outcome = interact(&mut terminal, paths, &config);
    ratatui::restore();
    match outcome? {
        None => Ok(ExitCode::SUCCESS),
        Some(id) => crate::attach::attach_id(paths, id, false),
    }
}

fn in_perilune() -> bool {
    std::env::var("TERM_PROGRAM").is_ok_and(|program| program == "Perilune")
}

/// Tells Perilune the panel is up, so its agents sidebar, which shows the same, closes.
fn announce() {
    if !in_perilune() {
        return;
    }
    let mut out = io::stdout();
    if let Err(err) = write!(out, "\x1b]5379;agents\x1b\\").and_then(|()| out.flush()) {
        eprintln!("peri: could not tell Perilune the agents panel opened: {err}");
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
    let board = Board::gather(paths, config, now_unix());
    let mut branches: HashMap<String, Option<String>> = HashMap::new();
    let mut branch = |cwd: Option<&str>| {
        let cwd = cwd?;
        branches
            .entry(cwd.to_owned())
            .or_insert_with(|| branch_of(cwd))
            .clone()
    };
    let mut session = |agents: Vec<SessionAgent>| -> Vec<Entry> {
        agents
            .into_iter()
            .map(|SessionAgent { session, status }| {
                Entry::Session(InSession {
                    branch: branch(status.cwd.as_deref()),
                    session,
                    status,
                })
            })
            .collect()
    };
    let needs_you = session(board.needs_you);
    let working = session(board.working);
    let waiting = session(board.waiting);
    let elsewhere = board
        .elsewhere
        .into_iter()
        .map(|agent| {
            Entry::Elsewhere(Outside {
                branch: branch(agent.cwd.as_deref().and_then(Path::to_str)),
                agent,
            })
        })
        .collect();
    vec![
        Section {
            title: "NEEDS YOU",
            entries: needs_you,
        },
        Section {
            title: "WORKING",
            entries: working,
        },
        Section {
            title: "WAITING",
            entries: waiting,
        },
        Section {
            title: "FINISHED",
            entries: board.finished.into_iter().map(Entry::Finished).collect(),
        },
        Section {
            title: "ELSEWHERE",
            entries: elsewhere,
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

/// Mouse reporting for as long as the panel is up, turned off however it ends.
struct MouseCapture;

impl MouseCapture {
    fn start() -> io::Result<Self> {
        crossterm::execute!(io::stdout(), EnableMouseCapture)?;
        Ok(Self)
    }
}

impl Drop for MouseCapture {
    fn drop(&mut self) {
        if let Err(err) = crossterm::execute!(io::stdout(), DisableMouseCapture) {
            eprintln!("peri: could not turn off mouse reporting: {err}");
        }
    }
}

/// Runs the panel until it is closed, or until an agent is chosen to attach to here.
fn interact(
    terminal: &mut DefaultTerminal,
    paths: &Paths,
    config: &AgentsConfig,
) -> Result<Option<SessionId>> {
    let _mouse = MouseCapture::start()?;
    let started = Instant::now();
    let mut panel = Panel::new(gather(paths, config));
    let mut refreshed = Instant::now();
    let mut previewed: Option<(Key, Instant)> = None;
    loop {
        if refreshed.elapsed() >= REFRESH {
            panel.replace(gather(paths, config));
            refreshed = Instant::now();
        }
        let size = terminal.size()?;
        let height = view::preview_height(Rect::new(0, 0, size.width, size.height));
        let stale = match (&previewed, panel.chosen()) {
            (Some((key, at)), Some(now)) => {
                key != now
                    || matches!(panel.entry(), Some(Entry::Session(_)))
                        && at.elapsed() >= PEEK_EVERY
            }
            _ => true,
        };
        if stale {
            panel.preview = panel
                .entry()
                .zip(height)
                .map(|(entry, height)| preview_of(paths, entry, height));
            previewed = panel.chosen().cloned().map(|key| (key, Instant::now()));
        }
        let model = Model {
            sections: &panel.sections,
            selected: panel.selected,
            preview: panel.preview.as_ref(),
            status: &panel.status,
            now_unix: now_unix(),
            pulse: (started.elapsed().as_millis() / PULSE.as_millis()).is_multiple_of(2),
        };
        let mut hits = Hits::default();
        terminal.draw(|frame| hits = view::draw(frame, &model, &mut panel.table))?;
        panel.hits = hits;
        if !event::poll(Duration::from_millis(150))? {
            continue;
        }
        match panel.on_event(&event::read()?, Instant::now()) {
            Command::Nothing => {}
            Command::Quit => return Ok(None),
            Command::Refresh => refreshed = Instant::now() - REFRESH,
            Command::Open => match panel.entry().map(|entry| open(paths, entry)) {
                Some(Opened::Attach(id)) => return Ok(Some(id)),
                Some(Opened::Note(note)) => panel.status = note,
                None => {}
            },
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
            Preview {
                title,
                lines,
                screen: true,
            }
        }
        Entry::Finished(run) => {
            let mut lines = run.last_lines.clone();
            lines.push(String::new());
            lines.push(match run.exit_code {
                Some(code) => format!(
                    "Ended {} ago with status {code}",
                    perilune_client::ago(now, run.ended_unix)
                ),
                None => format!("Ended {} ago", perilune_client::ago(now, run.ended_unix)),
            });
            Preview {
                title: format!("{} · finished", run.program),
                lines: note(lines),
                screen: false,
            }
        }
        Entry::Elsewhere(agent) => {
            let app = agent.agent.app.as_deref().unwrap_or("another app");
            Preview {
                title: format!("{} · in {app}", agent.agent.program),
                lines: note(vec![
                    format!("Running in {app}, process {}.", agent.agent.pid),
                    match agent.agent.activity {
                        Some(activity) if activity.state == AgentState::Working => {
                            "Busy now.".to_owned()
                        }
                        Some(activity) => format!(
                            "Idle for {}.",
                            perilune_client::ago(now, activity.since_unix)
                        ),
                        None => "It does not say whether it is busy.".to_owned(),
                    },
                    String::new(),
                    format!("Perilune can only show its own sessions; switch to {app} to see it."),
                ]),
                screen: false,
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
    if in_perilune() {
        let mut out = io::stdout();
        let asked = write!(out, "\x1b]5379;open;{id}\x1b\\").and_then(|()| out.flush());
        return Opened::Note(match asked {
            Ok(()) => format!("Opening {label} in Perilune."),
            Err(err) => format!("Could not ask Perilune to open {label}: {err}"),
        });
    }
    Opened::Attach(id)
}
