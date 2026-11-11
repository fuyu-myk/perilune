//! The panel's loop: gathering agents, following the selected one's conversation and
//! screen, drawing, and doing what the panel is asked.

use std::collections::HashMap;
use std::io::{self, Write};
use std::time::{Duration, Instant};

use anyhow::Result;
use crossterm::event::{
    self, DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
};
use perilune_client::Connection;
use perilune_config::{AgentsConfig, Config, Paths};
use perilune_proto::{AgentState, SessionId};
use ratatui::DefaultTerminal;
use ratatui::text::Line;

use super::actions::{self, Op, Outcome, Start};
use super::detail::Tab;
use super::panel::{Choice, Command, Mode, Panel};
use super::view::{self, Hits, Preview};
use super::{Conversations, Entry, gather, now_unix, preview};
use crate::announce::in_perilune;
use crate::sessions::current_session;

const REFRESH: Duration = Duration::from_secs(1);
const FOLLOW_EVERY: Duration = Duration::from_millis(500);
const POLL: Duration = Duration::from_millis(150);
/// Half a working agent's pulse.
const PULSE: Duration = Duration::from_millis(600);

/// Mouse reporting and bracketed paste for as long as the panel is up, turned off however
/// it ends.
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

/// Runs the panel until it is closed, or until a session is chosen to attach to here.
pub fn interact(
    terminal: &mut DefaultTerminal,
    paths: &Paths,
    config: &AgentsConfig,
) -> Result<Option<SessionId>> {
    let _modes = Modes::start()?;
    let started = Instant::now();
    let homes = perilune_client::Homes::from_env();
    let mut config = config.clone();
    let mut panel = Panel::new(Vec::new(), now_unix());
    panel.subagent_window = window_secs(&config);
    panel.replace(
        gather(paths, &config, &Conversations::Find(HashMap::new())),
        now_unix(),
    );
    panel.live = live(paths, &panel);
    let mut refreshed = Instant::now();
    let mut followed: Option<(Option<Choice>, Instant)> = None;
    loop {
        if refreshed.elapsed() >= REFRESH {
            // Settings changed while the panel is up apply at once; a config that does not
            // read keeps the last one that did.
            if let Ok(loaded) = Config::load(paths) {
                config = loaded.agents;
                panel.subagent_window = window_secs(&config);
            }
            let known = Conversations::Find(panel.take_conversations());
            panel.replace(gather(paths, &config, &known), now_unix());
            panel.live = live(paths, &panel);
            refreshed = Instant::now();
        }
        panel.sync(&homes);
        let due = followed.as_ref().is_none_or(|(choice, at)| {
            choice.as_ref() != panel.chosen() || at.elapsed() >= FOLLOW_EVERY
        });
        if due {
            follow(paths, &mut panel);
            followed = Some((panel.chosen().cloned(), Instant::now()));
        }
        let pulse = (started.elapsed().as_millis() / PULSE.as_millis()).is_multiple_of(2);
        let mut hits = Hits::default();
        terminal.draw(|frame| hits = view::draw(frame, &mut panel, pulse))?;
        panel.hits = hits;
        if !event::poll(POLL)? {
            continue;
        }
        let command = panel.on_event(&event::read()?, Instant::now());
        let acted = !matches!(command, Command::Nothing);
        let attach = match command {
            Command::Nothing => None,
            Command::Quit => return Ok(None),
            Command::Act(action) => {
                let start = panel.target().map(|target| {
                    actions::start(
                        action,
                        target,
                        panel.entry().and_then(|e| panel.conversation_of(e)),
                    )
                });
                start.and_then(|start| begin(paths, &mut panel, start))
            }
            Command::Run(op) => execute(paths, &mut panel, &op),
            Command::Send(compose) => execute(paths, &mut panel, &compose.op()),
        };
        if let Some(id) = attach {
            return Ok(Some(id));
        }
        if acted {
            // Whatever was done shows in the list sooner.
            refreshed = Instant::now().checked_sub(REFRESH).unwrap_or(refreshed);
        }
    }
}

fn window_secs(config: &AgentsConfig) -> u64 {
    u64::from(config.subagent_minutes) * 60
}

/// Ids of the sessions still running, for finished runs that can still be opened.
fn live(paths: &Paths, panel: &Panel) -> std::collections::HashSet<String> {
    super::entries(&panel.sections)
        .filter_map(|entry| match entry {
            Entry::Finished(run) => Some(run.session.clone()),
            _ => None,
        })
        .filter(|session| {
            session.parse::<SessionId>().is_ok() && paths.socket_path(session).exists()
        })
        .collect()
}

/// Reads what the selected agent said since last time, and its screen when that is shown.
fn follow(paths: &Paths, panel: &mut Panel) {
    if let Some(transcript) = panel.detail.transcript.as_mut() {
        let error = transcript.refresh().err().map(|err| err.to_string());
        // Said once, so it does not keep covering what an action reported.
        if let Some(err) = &error
            && panel.detail.read_error.as_ref() != Some(err)
        {
            panel.status = format!("Could not read its conversation: {err}");
        }
        panel.detail.read_error = error;
    }
    let wants_screen = panel.detail.tab == Tab::Screen || panel.detail.transcript.is_none();
    let main = panel.pick().is_some_and(|pick| pick.sub.is_none());
    if wants_screen && main {
        panel.detail.screen = panel.entry().map(|entry| screen_of(paths, entry));
    }
}

fn screen_of(paths: &Paths, entry: &Entry) -> Preview {
    let now = now_unix();
    let note = |lines: Vec<String>| Preview {
        lines: lines.into_iter().map(Line::from).collect(),
        screen: false,
    };
    match entry {
        Entry::Session(agent) => {
            match Connection::open(paths, agent.session.id).and_then(|mut c| c.peek()) {
                Ok((size, snapshot)) => Preview {
                    lines: preview::render(&snapshot, size, usize::from(size.rows)),
                    screen: true,
                },
                Err(err) => note(vec![format!("No screen: {err}")]),
            }
        }
        Entry::Finished(run) => {
            let mut lines = run.last_lines.clone();
            lines.push(String::new());
            let ago = perilune_client::ago(now, run.ended_unix);
            lines.push(match run.exit_code {
                Some(code) => format!("Ended {ago} ago with status {code}."),
                None => format!("Ended {ago} ago."),
            });
            note(lines)
        }
        Entry::Elsewhere(agent) => {
            let app = agent.agent.app.as_deref().unwrap_or("another app");
            let busy = match agent.agent.activity {
                Some(activity) if activity.state == AgentState::Working => "Busy now.".to_owned(),
                Some(activity) => {
                    format!(
                        "Idle for {}.",
                        perilune_client::ago(now, activity.since_unix)
                    )
                }
                None => "It does not say whether it is busy.".to_owned(),
            };
            note(vec![
                format!("Running in {app}, process {}.", agent.agent.pid),
                busy,
            ])
        }
    }
}

/// What starting an action leads to: done at once, a question, or a message to write.
fn begin(paths: &Paths, panel: &mut Panel, start: Start) -> Option<SessionId> {
    match start {
        Start::Run(op) => return execute(paths, panel, &op),
        Start::Confirm { question, op } => panel.mode = Mode::Confirm { question, op },
        Start::Compose(compose) => panel.mode = Mode::Compose(compose),
        Start::Unavailable(note) => panel.status = note,
    }
    None
}

fn execute(paths: &Paths, panel: &mut Panel, op: &Op) -> Option<SessionId> {
    if *op == Op::Open {
        return match panel.entry().map(|entry| open(paths, entry)) {
            Some(Opened::Attach(id)) => Some(id),
            Some(Opened::Note(note)) => {
                panel.status = note;
                None
            }
            None => None,
        };
    }
    match actions::run(paths, op) {
        Outcome::Note(note) => panel.status = note,
        Outcome::Show(id) => match show(paths, id, "the resumed conversation") {
            Opened::Attach(id) => return Some(id),
            Opened::Note(note) => panel.status = note,
        },
    }
    None
}

enum Opened {
    Note(String),
    Attach(SessionId),
}

fn open(paths: &Paths, entry: &Entry) -> Opened {
    match entry {
        Entry::Session(agent) => show(paths, agent.session.id, &agent.session.label()),
        Entry::Finished(run) => match run.session.parse::<SessionId>() {
            Ok(id) if paths.socket_path(id.as_str()).exists() => show(
                paths,
                id,
                run.session_name.as_deref().unwrap_or(&run.session),
            ),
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
fn show(paths: &Paths, id: SessionId, label: &str) -> Opened {
    if current_session() == Some(id) {
        return Opened::Note("That agent runs in this session.".to_owned());
    }
    if in_perilune() {
        let mut out = io::stdout();
        // Without the key a pane on another machine is not heard, so the note says why.
        let (key, unvouched) = match crate::sessions::own_key(paths) {
            Ok(key) => (key, None),
            Err(err) => (None, Some(err)),
        };
        let request = crate::sessions::open_request(id, key.as_ref());
        let asked = write!(out, "{request}").and_then(|()| out.flush());
        return Opened::Note(match (asked, unvouched) {
            (Ok(()), None) => format!("Opening {label} in Perilune."),
            (Ok(()), Some(err)) => {
                format!("Opening {label} in Perilune, without this session's key: {err}")
            }
            (Err(err), _) => format!("Could not ask Perilune to open {label}: {err}"),
        });
    }
    Opened::Attach(id)
}
