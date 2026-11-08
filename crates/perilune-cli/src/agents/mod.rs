//! `peri agents`: a panel to manage the AI agents in your sessions, those that finished
//! lately and those running elsewhere on the machine: what each said and did, its
//! subagents, and stopping, messaging and resuming them.

mod actions;
mod chat;
mod conversation;
mod detail;
#[cfg(test)]
mod fixtures;
mod graph;
mod interact;
mod list;
mod panel;
mod preview;
mod view;
mod wrap;

use std::collections::HashMap;
use std::io::{self, IsTerminal, Write};
use std::path::Path;
use std::process::ExitCode;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::Result;
use perilune_client::{Board, ExternalAgent, SessionAgent};
use perilune_config::{AgentsConfig, Config, Paths};
use perilune_prompt::Head;
use perilune_proto::{AgentRun, AgentStatus, SessionId, SessionInfo};

use conversation::Conversation;
pub(crate) use wrap::{titled, wrap as wrap_text, wrap_fit};

pub struct InSession {
    pub session: SessionInfo,
    pub status: AgentStatus,
    pub branch: Option<String>,
    pub conversation: Option<Conversation>,
}

pub struct Outside {
    pub agent: ExternalAgent,
    pub branch: Option<String>,
    pub conversation: Option<Conversation>,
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
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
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
    let outcome = interact::interact(&mut terminal, paths, &config);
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

/// What conversations to look up while gathering: none for a plain list, or each live
/// agent's, reusing what was found last time.
enum Conversations {
    Skip,
    Find(HashMap<Key, Conversation>),
}

fn gather(paths: &Paths, config: &AgentsConfig, conversations: &Conversations) -> Vec<Section> {
    let board = Board::gather(paths, config, now_unix());
    let home = match conversations {
        Conversations::Skip => None,
        Conversations::Find(_) => perilune_client::claude::home(),
    };
    let known = |key: Key| match conversations {
        Conversations::Find(known) => known.get(&key),
        Conversations::Skip => None,
    };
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
                    conversation: conversation::of_session(
                        home.as_deref(),
                        &status,
                        known(Key::Session(session.id)),
                    ),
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
                conversation: conversation::of_elsewhere(
                    home.as_deref(),
                    &agent,
                    known(Key::Elsewhere(agent.pid)),
                ),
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
    let sections = gather(paths, config, &Conversations::Skip);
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
