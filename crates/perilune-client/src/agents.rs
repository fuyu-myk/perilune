//! Agents running outside Perilune, found among this user's processes so they can be
//! listed beside the ones in sessions, though only sessions can be opened.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use perilune_config::AgentsConfig;
use perilune_pty::ProcessEntry;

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
}

/// Agents running anywhere on the machine outside Perilune's sessions, newest first.
pub fn elsewhere(config: &AgentsConfig) -> Vec<ExternalAgent> {
    let processes = perilune_pty::own_processes();
    find(
        &processes,
        config,
        perilune_pty::process_args,
        perilune_pty::process_path,
    )
    .into_iter()
    .map(|agent| ExternalAgent {
        cwd: perilune_pty::process_cwd(agent.pid),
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
