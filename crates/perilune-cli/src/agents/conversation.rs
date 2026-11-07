//! The conversation behind an agent: its Claude Code session, transcript and subagents.

use std::path::{Path, PathBuf};

use perilune_client::ExternalAgent;
use perilune_client::claude::{self, Subagent};
use perilune_proto::{AgentRun, AgentStatus};

/// Subagents still running are listed under their agent, and finished ones this recently.
const RECENT_SECS: u64 = 10 * 60;
/// A subagent whose transcript changed this recently counts as working.
const BUSY_SECS: u64 = 30;
/// The only harness whose conversations can be resumed by id.
const RESUMABLE: &str = "claude";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Conversation {
    pub id: String,
    pub transcript: PathBuf,
    pub subagents: Vec<Subagent>,
}

impl Conversation {
    fn at(id: String, transcript: PathBuf) -> Self {
        Self {
            subagents: claude::subagents(&transcript),
            id,
            transcript,
        }
    }

    pub fn subagent(&self, id: &str) -> Option<&Subagent> {
        self.subagents.iter().find(|agent| agent.id == id)
    }

    /// The subagents worth a row in the list, parents before their children, each with its
    /// depth below the agent. A finished parent stays while a child is shown.
    pub fn shown(&self, now_unix: u64) -> Vec<(usize, &Subagent)> {
        self.subtree(None, 0, now_unix)
    }

    fn subtree(
        &self,
        parent: Option<&str>,
        depth: usize,
        now_unix: u64,
    ) -> Vec<(usize, &Subagent)> {
        // Deeper than there are subagents means the parents form a loop.
        if depth > self.subagents.len() {
            return Vec::new();
        }
        let mut rows = Vec::new();
        for agent in self
            .subagents
            .iter()
            .filter(|agent| agent.parent.as_deref() == parent)
        {
            let below = self.subtree(Some(&agent.id), depth + 1, now_unix);
            let recent = !agent.finished || agent.active_unix + RECENT_SECS >= now_unix;
            if recent || !below.is_empty() {
                rows.push((depth, agent));
                rows.extend(below);
            }
        }
        rows
    }
}

/// What a subagent is up to, judged from its metadata and how lately it wrote.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubState {
    Working,
    /// Not finished, but quiet for a while: waiting on its parent, or stopped without
    /// saying so.
    Quiet,
    Done,
}

pub fn sub_state(agent: &Subagent, now_unix: u64) -> SubState {
    if agent.finished {
        SubState::Done
    } else if agent.active_unix + BUSY_SECS >= now_unix {
        SubState::Working
    } else {
        SubState::Quiet
    }
}

pub fn of_session(home: Option<&Path>, status: &AgentStatus) -> Option<Conversation> {
    let home = home?;
    let session = claude::session_of(home, status.pid?, 0)?;
    let cwd = session.cwd.as_deref().or(status.cwd.as_deref());
    let transcript = claude::transcript_of(home, &session.id, cwd)?;
    Some(Conversation::at(session.id, transcript))
}

pub fn of_elsewhere(home: Option<&Path>, agent: &ExternalAgent) -> Option<Conversation> {
    let home = home?;
    let session = claude::session_of(home, agent.pid, agent.started_unix)?;
    let cwd = session
        .cwd
        .clone()
        .or_else(|| Some(agent.cwd.as_deref()?.to_str()?.to_owned()));
    let transcript = claude::transcript_of(home, &session.id, cwd.as_deref())?;
    Some(Conversation::at(session.id, transcript))
}

/// The conversation an ended Claude Code run last wrote, found by its folder and times.
pub fn of_finished(home: Option<&Path>, run: &AgentRun) -> Option<Conversation> {
    if run.program != RESUMABLE {
        return None;
    }
    let (id, transcript) =
        claude::ended_in(home?, run.cwd.as_deref()?, run.started_unix, run.ended_unix)?;
    Some(Conversation::at(id, transcript))
}

pub fn resumable(program: &str) -> bool {
    program == RESUMABLE
}

#[cfg(test)]
mod tests {
    use super::*;

    fn agent(id: &str, parent: Option<&str>, finished: bool, active_unix: u64) -> Subagent {
        Subagent {
            id: id.into(),
            kind: None,
            description: None,
            tool_use: None,
            parent: parent.map(str::to_owned),
            background: false,
            finished,
            transcript: PathBuf::new(),
            active_unix,
        }
    }

    #[test]
    fn running_and_recent_subagents_are_shown_under_their_parents() {
        let conversation = Conversation {
            id: "s".into(),
            transcript: PathBuf::new(),
            subagents: vec![
                agent("old", None, true, 0),
                agent("a", None, false, 5000),
                agent("b", Some("a"), true, 4900),
                agent("c", None, true, 4950),
                agent("d", Some("old"), false, 5000),
            ],
        };
        let shown: Vec<(usize, &str)> = conversation
            .shown(5000)
            .into_iter()
            .map(|(depth, agent)| (depth, agent.id.as_str()))
            .collect();
        assert_eq!(shown, [(0, "old"), (1, "d"), (0, "a"), (1, "b"), (0, "c")]);
    }

    #[test]
    fn subagent_states_follow_how_lately_they_wrote() {
        assert_eq!(
            sub_state(&agent("a", None, false, 100), 110),
            SubState::Working
        );
        assert_eq!(
            sub_state(&agent("a", None, false, 100), 500),
            SubState::Quiet
        );
        assert_eq!(sub_state(&agent("a", None, true, 100), 110), SubState::Done);
    }
}
