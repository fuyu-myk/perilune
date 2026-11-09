//! Agents to list: those in sessions, from the status files their hosts keep; recently
//! finished ones, from the shared history; and those running outside Perilune, found
//! among this user's processes, which can be listed but not opened.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use std::cmp::Reverse;

use perilune_config::{AgentsConfig, Paths};
use perilune_proto::{AgentRun, AgentState, AgentStatus, SessionId, SessionInfo};
use perilune_pty::ProcessEntry;

use crate::Result;
use crate::claude::Activity;

/// An agent in one of this user's sessions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionAgent {
    pub session: SessionInfo,
    pub status: AgentStatus,
}

/// Agents in running sessions. Hosts that predate agent tracking keep no status file, so
/// their sessions are left out.
pub fn in_sessions(paths: &Paths) -> Result<Vec<SessionAgent>> {
    Ok(crate::live_sessions(paths)?
        .into_iter()
        .filter_map(|session| {
            let status = status_of(paths, session.id)?;
            Some(SessionAgent { session, status })
        })
        .collect())
}

/// What the agent in one session is doing, from its host's status file alone, without
/// connecting: cheap enough to ask every second.
pub fn status_of(paths: &Paths, id: SessionId) -> Option<AgentStatus> {
    let text = std::fs::read(paths.agent_status_path(id.as_str())).ok()?;
    serde_json::from_slice(&text).ok()
}

/// How long ago, in the largest whole unit: "12s", "4m", "3h", "2d".
pub fn ago(now_unix: u64, then_unix: u64) -> String {
    let seconds = now_unix.saturating_sub(then_unix);
    match seconds {
        0..60 => format!("{seconds}s"),
        60..3600 => format!("{}m", seconds / 60),
        3600..86_400 => format!("{}h", seconds / 3600),
        _ => format!("{}d", seconds / 86_400),
    }
}

/// A directory's own name, which is what fits a narrow column and tells projects apart.
pub fn folder_name(dir: &str) -> &str {
    dir.trim_end_matches('/')
        .rsplit('/')
        .find(|part| !part.is_empty())
        .unwrap_or(dir)
}

/// Every agent to show, grouped by what it needs.
#[derive(Debug, Clone, Default)]
pub struct Board {
    /// The one that has waited longest first.
    pub needs_you: Vec<SessionAgent>,
    pub working: Vec<SessionAgent>,
    pub waiting: Vec<SessionAgent>,
    pub finished: Vec<AgentRun>,
    pub elsewhere: Vec<ExternalAgent>,
}

impl Board {
    pub fn gather(paths: &Paths, config: &AgentsConfig, now_unix: u64) -> Self {
        let mut board = Board::default();
        for agent in in_sessions(paths).unwrap_or_default() {
            match agent.status.state {
                AgentState::NeedsInput => board.needs_you.push(agent),
                AgentState::Working => board.working.push(agent),
                AgentState::Waiting => board.waiting.push(agent),
            }
        }
        board.needs_you.sort_by_key(|agent| agent.status.since_unix);
        board
            .working
            .sort_by_key(|agent| Reverse(agent.status.started_unix));
        board
            .waiting
            .sort_by_key(|agent| Reverse(agent.status.since_unix));
        board.finished = history(paths, config.history_hours, now_unix);
        board.elsewhere = elsewhere(config);
        board
    }

    pub fn is_empty(&self) -> bool {
        self.needs_you.is_empty()
            && self.working.is_empty()
            && self.waiting.is_empty()
            && self.finished.is_empty()
            && self.elsewhere.is_empty()
    }
}

/// Agents that ended within `hours` of `now_unix`, newest first. Lines that do not read
/// as a run are skipped.
pub fn history(paths: &Paths, hours: u32, now_unix: u64) -> Vec<AgentRun> {
    let Ok(text) = std::fs::read_to_string(paths.agent_history_path()) else {
        return Vec::new();
    };
    let cutoff = now_unix.saturating_sub(u64::from(hours) * 3600);
    let mut runs: Vec<AgentRun> = text
        .lines()
        .filter_map(|line| serde_json::from_str::<AgentRun>(line).ok())
        .filter(|run| run.ended_unix >= cutoff)
        .collect();
    runs.sort_by_key(|run| Reverse(run.ended_unix));
    runs
}

/// Perilune's session host, whose descendants the sessions already track.
const HOST: &str = "perilune-host";
/// Programs that hold other terminals, named instead of the app around them.
const MULTIPLEXERS: &[&str] = &["tmux", "screen", "zellij"];
/// Far enough up any real process tree; stops a loop in a racing process table.
const MAX_DEPTH: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExternalAgent {
    pub program: String,
    pub pid: i32,
    pub cwd: Option<PathBuf>,
    pub started_unix: u64,
    /// The app or terminal it runs in, such as "Claude", "Visual Studio Code" or "tmux".
    pub app: Option<String>,
    /// What it is doing, for agents that say so.
    pub activity: Option<Activity>,
}

/// Whether `pid` is still the process that started at `started_unix`, not a later one
/// given the same pid.
pub fn still_running(pid: i32, started_unix: u64) -> bool {
    perilune_pty::own_processes()
        .iter()
        .any(|process| process.pid == pid && process.started_unix == started_unix)
}

/// Agents running anywhere on the machine outside Perilune's sessions, newest first.
pub fn elsewhere(config: &AgentsConfig) -> Vec<ExternalAgent> {
    let processes = perilune_pty::own_processes();
    let claude = crate::claude::home();
    find(
        &processes,
        config,
        perilune_pty::process_args,
        perilune_pty::process_path,
    )
    .into_iter()
    .map(|agent| ExternalAgent {
        cwd: perilune_pty::process_cwd(agent.pid),
        activity: claude
            .as_deref()
            .and_then(|home| crate::claude::session_of(home, agent.pid, agent.started_unix))
            .and_then(|session| session.activity),
        ..agent
    })
    .collect()
}

/// The agents in `processes`, with the OS lookups passed in.
fn find(
    processes: &[ProcessEntry],
    config: &AgentsConfig,
    args_of: impl Fn(i32) -> Option<Vec<String>>,
    path_of: impl Fn(i32) -> Option<PathBuf>,
) -> Vec<ExternalAgent> {
    let by_pid: HashMap<i32, &ProcessEntry> = processes.iter().map(|p| (p.pid, p)).collect();
    let ancestors = |pid: i32| {
        let mut seen = HashSet::new();
        std::iter::successors(by_pid.get(&pid).copied(), |process| {
            by_pid.get(&process.parent).copied()
        })
        .skip(1)
        .take_while(move |process| process.pid > 1 && seen.insert(process.pid))
        .take(MAX_DEPTH)
    };
    let agents: HashMap<i32, &str> = processes
        .iter()
        .filter_map(|process| {
            let args = if AgentsConfig::needs_args(&process.name) {
                args_of(process.pid).unwrap_or_default()
            } else {
                Vec::new()
            };
            Some((process.pid, config.program_of(&process.name, &args)?))
        })
        .collect();
    let mut found: Vec<ExternalAgent> = agents
        .iter()
        .filter(|(pid, _)| {
            !ancestors(**pid).any(|parent| parent.name == HOST || agents.contains_key(&parent.pid))
        })
        .filter_map(|(pid, program)| {
            let process = by_pid.get(pid)?;
            Some(ExternalAgent {
                program: (*program).to_owned(),
                pid: *pid,
                cwd: None,
                started_unix: process.started_unix,
                app: app_of(ancestors(*pid), &path_of),
                activity: None,
            })
        })
        .collect();
    found.sort_by(|a, b| b.started_unix.cmp(&a.started_unix).then(a.pid.cmp(&b.pid)));
    found
}

/// The nearest app bundle or multiplexer above a process, else its outermost ancestor.
fn app_of<'a>(
    ancestors: impl Iterator<Item = &'a ProcessEntry>,
    path_of: &impl Fn(i32) -> Option<PathBuf>,
) -> Option<String> {
    let mut outermost = None;
    for process in ancestors {
        if MULTIPLEXERS.contains(&process.name.as_str()) {
            return Some(process.name.clone());
        }
        if process.name == "sshd" {
            return Some("ssh".to_owned());
        }
        if let Some(app) = path_of(process.pid).as_deref().and_then(bundle_name) {
            return Some(app);
        }
        outermost = Some(process.name.clone());
    }
    outermost
}

/// "Visual Studio Code" for anything inside `.../Visual Studio Code.app/...`.
fn bundle_name(path: &Path) -> Option<String> {
    path.components().find_map(|part| {
        let name = part.as_os_str().to_str()?;
        name.strip_suffix(".app").map(str::to_owned)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn process(pid: i32, parent: i32, name: &str) -> ProcessEntry {
        ProcessEntry {
            pid,
            parent,
            name: name.to_owned(),
            started_unix: 1_000 + pid as u64,
        }
    }

    fn table() -> Vec<ProcessEntry> {
        vec![
            process(1, 0, "launchd"),
            process(10, 1, "Code"),
            process(11, 10, "Code Helper (Plugin)"),
            process(12, 11, "zsh"),
            process(13, 12, "node"),
            process(14, 13, "codex"),
            process(20, 1, "perilune-host"),
            process(21, 20, "fish"),
            process(22, 21, "claude"),
            process(30, 1, "tmux"),
            process(31, 30, "bash"),
            process(32, 31, "aider"),
            process(40, 1, "Claude"),
            process(41, 40, "claude"),
            process(50, 1, "node"),
        ]
    }

    fn args(pid: i32) -> Option<Vec<String>> {
        let list: &[&str] = match pid {
            13 => &["node", "/opt/homebrew/bin/codex"],
            50 => &["node", "server.js"],
            _ => return None,
        };
        Some(list.iter().map(|arg| (*arg).to_owned()).collect())
    }

    fn path(pid: i32) -> Option<PathBuf> {
        Some(PathBuf::from(match pid {
            10 => "/Applications/Visual Studio Code.app/Contents/MacOS/Electron",
            11 => {
                "/Applications/Visual Studio Code.app/Contents/Frameworks/Code Helper (Plugin).app/Contents/MacOS/Code Helper (Plugin)"
            }
            40 => "/Applications/Claude.app/Contents/MacOS/Claude",
            _ => return None,
        }))
    }

    #[test]
    fn agents_outside_sessions_are_found_once_with_the_app_they_run_in() {
        let config = AgentsConfig::default();
        let found: Vec<(String, i32, Option<String>)> = find(&table(), &config, args, path)
            .into_iter()
            .map(|agent| (agent.program, agent.pid, agent.app))
            .collect();
        assert_eq!(
            found,
            [
                ("claude".into(), 41, Some("Claude".into())),
                ("aider".into(), 32, Some("tmux".into())),
                ("codex".into(), 13, Some("Visual Studio Code".into())),
            ]
        );
    }

    #[test]
    fn the_first_bundle_in_a_path_names_the_app() {
        let helper = Path::new("/A/Visual Studio Code.app/Contents/Frameworks/Helper.app/x");
        assert_eq!(bundle_name(helper).as_deref(), Some("Visual Studio Code"));
        assert_eq!(bundle_name(Path::new("/usr/bin/zsh")), None);
    }
}

#[cfg(test)]
mod history_tests {
    use super::*;

    #[test]
    fn ages_and_folders_read_short() {
        assert_eq!(ago(100, 88), "12s");
        assert_eq!(ago(10_000, 9_700), "5m");
        assert_eq!(ago(100_000, 90_000), "2h");
        assert_eq!(ago(400_000, 200_000), "2d");
        assert_eq!(folder_name("~/Documents/Coding/perilune"), "perilune");
        assert_eq!(folder_name("/work/"), "work");
        assert_eq!(folder_name("~"), "~");
    }

    #[test]
    fn the_history_lists_recent_runs_newest_first() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().to_path_buf();
        let paths = Paths::from_lookup(|key| (key == "HOME").then(|| home.clone())).unwrap();
        let run = |ended_unix: u64, task: &str| AgentRun {
            program: "claude".into(),
            session: "abcdefgh".into(),
            session_name: None,
            task: Some(task.into()),
            cwd: None,
            branch: None,
            started_unix: ended_unix - 10,
            ended_unix,
            exit_code: Some(0),
            last_lines: Vec::new(),
            conversation: None,
        };
        let lines: Vec<String> = [
            run(100, "old"),
            run(90_000, "earlier"),
            run(95_000, "latest"),
        ]
        .iter()
        .map(|run| serde_json::to_string(run).unwrap())
        .chain(["not json".to_owned()])
        .collect();
        std::fs::create_dir_all(&paths.data_dir).unwrap();
        std::fs::write(paths.agent_history_path(), lines.join("\n")).unwrap();
        let tasks: Vec<String> = history(&paths, 24, 96_000)
            .into_iter()
            .filter_map(|run| run.task)
            .collect();
        assert_eq!(tasks, ["latest", "earlier"]);
    }
}
