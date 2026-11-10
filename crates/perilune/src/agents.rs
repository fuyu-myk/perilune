//! Agents in the app: the sidebar that lists them, notices for agents in tabs you are not
//! looking at, and `peri agents` floating over a window.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use iced::futures::stream::{self, Stream};
use iced::{Subscription, Task, time, window};
use perilune_client::{Board, sibling_binary};
use perilune_config::{AgentsConfig, Paths};
use perilune_prompt::Head;
use perilune_proto::{AgentState, AgentStatus, SessionId};

use crate::app::{App, Message};
use crate::lifecycle::Closing;
use crate::overlay::Overlay;
use crate::pane::{Origin, Pane, PaneId};

const CHECK_EVERY: Duration = Duration::from_secs(1);

/// Everything the sidebar shows, gathered away from the event loop.
#[derive(Debug, Default)]
pub struct Shown {
    pub board: Board,
    /// The branch checked out in each directory an agent works in.
    pub branches: HashMap<String, String>,
    /// Finished runs whose session is still there to open.
    pub live: HashSet<SessionId>,
    pub at_unix: u64,
}

/// The agent in each session open in a tab, as last read.
pub type Statuses = Vec<(SessionId, Option<AgentStatus>)>;

/// A notice for a tab out of sight, kept until it can go out.
#[derive(Debug)]
pub struct Notice {
    pub pane: PaneId,
    pub title: String,
    pub body: String,
}

#[derive(Default)]
pub struct AgentsState {
    pub shown: Option<Arc<Shown>>,
    loading: bool,
    /// The program and state last seen in each open session, to notice changes.
    seen: HashMap<SessionId, (String, AgentState)>,
    pending: Vec<Notice>,
}

impl AgentsState {
    /// Whether an AI agent was last seen in the foreground of `session`.
    pub fn runs_agent(&self, session: SessionId) -> bool {
        self.seen.contains_key(&session)
    }
}

pub fn now_unix() -> u64 {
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

fn gather(paths: &Paths, config: &AgentsConfig) -> Shown {
    let at_unix = now_unix();
    let board = Board::gather(paths, config, at_unix);
    let directories = board
        .needs_you
        .iter()
        .chain(&board.working)
        .chain(&board.waiting)
        .filter_map(|agent| agent.status.cwd.clone())
        .chain(board.finished.iter().filter_map(|run| run.cwd.clone()))
        .chain(
            board
                .elsewhere
                .iter()
                .filter_map(|agent| agent.cwd.as_deref()?.to_str().map(str::to_owned)),
        );
    let mut branches = HashMap::new();
    for cwd in directories {
        if !branches.contains_key(&cwd)
            && let Some(branch) = branch_of(&cwd)
        {
            branches.insert(cwd, branch);
        }
    }
    let live = board
        .finished
        .iter()
        .filter_map(|run| run.session.parse::<SessionId>().ok())
        .filter(|id| paths.socket_path(id.as_str()).exists())
        .collect();
    Shown {
        board,
        branches,
        live,
        at_unix,
    }
}

/// The sessions open in tabs, whose agents are read away from the event loop.
#[derive(Debug, Clone, Hash)]
struct Watched {
    paths: Paths,
    sessions: Vec<SessionId>,
}

impl Watched {
    fn read(&self) -> Statuses {
        self.sessions
            .iter()
            .map(|id| (*id, perilune_client::status_of(&self.paths, *id)))
            .collect()
    }
}

/// Reads the agents once a second and speaks up only when something changed.
fn watch(watched: &Watched) -> impl Stream<Item = Message> + use<> {
    let watched = Arc::new(watched.clone());
    stream::unfold(None, move |last: Option<Statuses>| {
        let watched = Arc::clone(&watched);
        async move {
            loop {
                if last.is_some() {
                    tokio::time::sleep(CHECK_EVERY).await;
                }
                let reader = Arc::clone(&watched);
                let now = tokio::task::spawn_blocking(move || reader.read())
                    .await
                    .inspect_err(|err| eprintln!("perilune: reading agents failed: {err}"))
                    .ok()?;
                if last.as_ref() != Some(&now) {
                    return Some((Message::AgentStatuses(now.clone()), Some(now)));
                }
            }
        }
    })
}

/// What deserves a notice between two looks at a session's agent.
#[derive(Debug, PartialEq, Eq)]
enum Change {
    NeedsYou,
    Finished(String),
}

fn change(before: Option<&(String, AgentState)>, now: Option<&AgentStatus>) -> Option<Change> {
    match (before, now) {
        (Some((_, was)), Some(now))
            if now.state == AgentState::NeedsInput && *was != AgentState::NeedsInput =>
        {
            Some(Change::NeedsYou)
        }
        (Some((program, _)), None) => Some(Change::Finished(program.clone())),
        _ => None,
    }
}

impl App {
    pub fn agent_subscriptions(&self) -> Subscription<Message> {
        let mut sessions: Vec<SessionId> =
            self.panes.values().filter_map(Pane::session_id).collect();
        sessions.sort_unstable();
        sessions.dedup();
        let mut subscriptions = Vec::new();
        if !sessions.is_empty() {
            let watched = Watched {
                paths: self.paths.clone(),
                sessions,
            };
            subscriptions.push(Subscription::run_with(watched, watch));
        }
        let sidebar_open = self.windows.values().any(|state| state.agents_sidebar);
        if sidebar_open || !self.agents.pending.is_empty() {
            subscriptions.push(time::every(CHECK_EVERY).map(|_| Message::AgentsTick));
        }
        Subscription::batch(subscriptions)
    }

    /// Once a second while a sidebar is open or a notice waits: both are brought up to date.
    pub fn on_agents_tick(&mut self) -> Task<Message> {
        self.flush_notices();
        if self.windows.values().any(|state| state.agents_sidebar) {
            self.load_agents()
        } else {
            Task::none()
        }
    }

    pub fn load_agents(&mut self) -> Task<Message> {
        if self.agents.loading {
            return Task::none();
        }
        self.agents.loading = true;
        let paths = self.paths.clone();
        let config = self.config.agents.clone();
        Task::perform(
            async move {
                tokio::task::spawn_blocking(move || gather(&paths, &config))
                    .await
                    .inspect_err(|err| eprintln!("perilune: listing agents failed: {err}"))
                    .ok()
            },
            |shown| Message::AgentsLoaded(shown.map(Arc::new)),
        )
    }

    pub fn on_agents_loaded(&mut self, shown: Option<Arc<Shown>>) {
        self.agents.loading = false;
        if shown.is_some() {
            self.agents.shown = shown;
        }
    }

    /// The host notifies only for sessions nobody has open; the app covers the rest, for
    /// tabs out of sight.
    pub fn on_agent_statuses(&mut self, statuses: Statuses) -> Task<Message> {
        let panes: HashMap<SessionId, PaneId> = self
            .panes
            .values()
            .filter_map(|pane| Some((pane.session_id()?, pane.id)))
            .collect();
        let enabled = self.config.app.notifications.enabled;
        let needs = enabled && self.config.agents.notify_needs_input;
        let finished = enabled && self.config.agents.notify_finished;
        let mut tasks = Vec::new();
        let mut seen = HashMap::new();
        for (session, status) in statuses {
            let Some(&pane) = panes.get(&session) else {
                continue;
            };
            match (
                change(self.agents.seen.get(&session), status.as_ref()),
                &status,
            ) {
                (Some(Change::NeedsYou), Some(now)) if needs => {
                    self.agents.pending.push(Notice {
                        pane,
                        title: format!("{} needs you", now.program),
                        body: now
                            .message
                            .clone()
                            .or_else(|| now.task.clone())
                            .unwrap_or_default(),
                    });
                    tasks.push(self.attention_for(pane));
                }
                (Some(Change::Finished(program)), _) if finished => {
                    self.agents.pending.push(Notice {
                        pane,
                        title: format!("{program} finished"),
                        body: String::new(),
                    });
                }
                _ => {}
            }
            if let Some(status) = status {
                seen.insert(session, (status.program, status.state));
            }
        }
        self.agents.seen = seen;
        self.flush_notices();
        Task::batch(tasks)
    }

    /// Notices that could not go out yet wait for the next tick.
    fn flush_notices(&mut self) {
        let pending = std::mem::take(&mut self.agents.pending);
        if !pending.is_empty() && !self.notify_agents(&pending) {
            self.agents.pending = pending;
        }
    }

    pub fn toggle_agents_sidebar(&mut self, window: window::Id) -> Task<Message> {
        let Some(state) = self.windows.get_mut(&window) else {
            return Task::none();
        };
        state.agents_sidebar = !state.agents_sidebar;
        if state.agents_sidebar {
            return self.load_agents();
        }
        Task::none()
    }

    /// `peri agents` opened floating over a window, so the sidebar there, which shows the
    /// same agents, closes. In a tab it is a full-screen program, which puts the sidebars
    /// away until it quits.
    pub fn hide_agents_sidebar(&mut self, pane: PaneId) {
        let window = self.floating_window(pane);
        if let Some(state) = window.and_then(|window| self.windows.get_mut(&window)) {
            state.agents_sidebar = false;
        }
    }

    /// A `peri` view, such as `agents` or `log`, over the window in a session of its own
    /// that ends when it closes; it runs in the focused pane's folder.
    pub fn toggle_floating(&mut self, window: window::Id, view: &str) -> Task<Message> {
        let Some(state) = self.windows.get(&window) else {
            return Task::none();
        };
        if state.floating.is_some() {
            self.close_floating(window);
            return Task::none();
        }
        let peri = self
            .binaries
            .as_ref()
            .map(crate::binaries::Binaries::peri)
            .or_else(|| sibling_binary("peri"));
        let Some(peri) = peri else {
            self.notice = Some("Could not find peri beside Perilune.".into());
            return Task::none();
        };
        if matches!(self.overlays.get(&window), Some(Overlay::Search(_))) {
            self.dismiss_overlay(window);
        }
        let mut options = self.spawn_options(self.focused_cwd(window));
        options.command = vec![peri.into_os_string(), view.into()];
        options.login = false;
        options.ephemeral = true;
        let pane = self.start_pane(Origin::New(Box::new(options)), Some(window));
        if let Some(state) = self.windows.get_mut(&window) {
            state.floating = Some(pane);
        }
        Task::none()
    }

    pub fn close_floating(&mut self, window: window::Id) {
        let pane = self
            .windows
            .get_mut(&window)
            .and_then(|state| state.floating.take());
        if let Some(pane) = pane {
            self.drop_pane(pane, Closing::End);
        }
    }

    /// The window a floating pane belongs to.
    pub fn floating_window(&self, pane: PaneId) -> Option<window::Id> {
        self.windows
            .iter()
            .find(|(_, state)| state.floating == Some(pane))
            .map(|(window, _)| *window)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status(state: AgentState) -> AgentStatus {
        AgentStatus {
            program: "claude".into(),
            state,
            task: None,
            message: None,
            cwd: None,
            started_unix: 0,
            since_unix: 0,
            pid: None,
        }
    }

    #[test]
    fn a_session_runs_an_agent_while_one_is_seen_in_it() {
        let session = SessionId::random();
        let mut agents = AgentsState::default();
        assert!(!agents.runs_agent(session));
        agents
            .seen
            .insert(session, ("claude".to_owned(), AgentState::Waiting));
        assert!(agents.runs_agent(session));
    }

    #[test]
    fn a_notice_comes_when_an_agent_starts_needing_you_or_ends() {
        let working = ("claude".to_owned(), AgentState::Working);
        let needing = ("claude".to_owned(), AgentState::NeedsInput);
        let asks = status(AgentState::NeedsInput);
        assert_eq!(change(Some(&working), Some(&asks)), Some(Change::NeedsYou));
        assert_eq!(change(Some(&needing), Some(&asks)), None, "only once");
        assert_eq!(
            change(None, Some(&asks)),
            None,
            "first look is not a change"
        );
        assert_eq!(
            change(Some(&working), None),
            Some(Change::Finished("claude".into()))
        );
        assert_eq!(change(None, None), None);
    }
}
