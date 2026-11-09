//! The conversation behind an agent: its Claude Code session, transcript and subagents.

use std::path::{Path, PathBuf};

use perilune_client::ExternalAgent;
use perilune_client::claude::{self, Subagent};
use perilune_proto::{AgentRun, AgentStatus};

/// A subagent whose transcript changed this recently counts as working.
const BUSY_SECS: u64 = 30;
/// The only harness whose conversations are read, and resumed by id.
const CLAUDE: &str = claude::PROGRAM;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Conversation {
    pub id: String,
    pub transcript: PathBuf,
    pub subagents: Vec<Subagent>,
}

impl Conversation {
    /// The conversation `id`, reusing what `known` found when it is the same one.
    fn at(
        id: String,
        cwd: Option<&str>,
        home: &Path,
        known: Option<&Conversation>,
    ) -> Option<Self> {
        if let Some(known) = known.filter(|known| known.id == id) {
            return Some(Self {
                subagents: claude::subagents_after(&known.transcript, &known.subagents),
                id,
                transcript: known.transcript.clone(),
            });
        }
        let transcript = claude::transcript_of(home, &id, cwd)?;
        Some(Self {
            subagents: claude::subagents(&transcript),
            id,
            transcript,
        })
    }

    pub fn subagent(&self, id: &str) -> Option<&Subagent> {
        self.subagents.iter().find(|agent| agent.id == id)
    }

    /// The subagents active within `window_secs`, parents before their children, each with
    /// its depth below the agent. A parent stays while a child is shown. Unfinished ones
    /// that went quiet long ago were stopped without saying so, and are left out.
    pub fn shown(&self, now_unix: u64, window_secs: u64) -> Vec<(usize, &Subagent)> {
        if window_secs == 0 {
            return Vec::new();
        }
        self.subtree(None, 0, now_unix, window_secs)
    }

    fn subtree(
        &self,
        parent: Option<&str>,
        depth: usize,
        now_unix: u64,
        window_secs: u64,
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
            let below = self.subtree(Some(&agent.id), depth + 1, now_unix, window_secs);
            // One just started may have written nothing yet.
            let starting = !agent.finished && agent.active_unix == 0;
            let recent = starting || agent.active_unix + window_secs >= now_unix;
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

/// An agent's conversation, when it is Claude Code; `known` is what was found last time.
pub fn of_session(
    home: Option<&Path>,
    status: &AgentStatus,
    known: Option<&Conversation>,
) -> Option<Conversation> {
    if status.program != CLAUDE {
        return None;
    }
    let home = home?;
    let session = claude::session_of(home, status.pid?, 0)?;
    let cwd = session.cwd.as_deref().or(status.cwd.as_deref());
    Conversation::at(session.id.clone(), cwd, home, known)
}

pub fn of_elsewhere(
    home: Option<&Path>,
    agent: &ExternalAgent,
    known: Option<&Conversation>,
) -> Option<Conversation> {
    if agent.program != CLAUDE {
        return None;
    }
    let home = home?;
    let session = claude::session_of(home, agent.pid, agent.started_unix)?;
    let cwd = session
        .cwd
        .clone()
        .or_else(|| Some(agent.cwd.as_deref()?.to_str()?.to_owned()));
    Conversation::at(session.id.clone(), cwd.as_deref(), home, known)
}

/// The conversation an ended Claude Code run was last in, as its host recorded it.
pub fn of_finished(home: Option<&Path>, run: &AgentRun) -> Option<Conversation> {
    if run.program != CLAUDE {
        return None;
    }
    let home = home?;
    if let Some(id) = &run.conversation {
        return Conversation::at(id.clone(), run.cwd.as_deref(), home, None);
    }
    // Older hosts leave only the folder and times, which another agent there may share.
    let (id, transcript) =
        claude::ended_in(home, run.cwd.as_deref()?, run.started_unix, run.ended_unix)?;
    Some(Conversation {
        subagents: claude::subagents(&transcript),
        id,
        transcript,
    })
}

pub fn resumable(program: &str) -> bool {
    program == CLAUDE
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, UNIX_EPOCH};

    use super::*;
    use crate::agents::{Entry, fixtures};

    #[test]
    fn an_ended_run_opens_the_conversation_its_host_saw() {
        let home = tempfile::tempdir().unwrap();
        let project = claude::project_dir(home.path(), "/work/perilune");
        std::fs::create_dir_all(&project).unwrap();
        // Both written while the run lasted, and another agent in the folder wrote last.
        for (id, at) in [("mine", 30), ("theirs", 50)] {
            let file = std::fs::File::create(project.join(format!("{id}.jsonl"))).unwrap();
            file.set_modified(UNIX_EPOCH + Duration::from_secs(at))
                .unwrap();
        }
        let found = |conversation: Option<&str>| {
            let Entry::Finished(run) = fixtures::finished(CLAUDE) else {
                unreachable!("the fixture is a finished run")
            };
            let run = AgentRun {
                conversation: conversation.map(str::to_owned),
                ..run
            };
            of_finished(Some(home.path()), &run).map(|found| found.id)
        };
        assert_eq!(found(Some("mine")).as_deref(), Some("mine"));
        assert_eq!(
            found(None).as_deref(),
            Some("theirs"),
            "older hosts leave only the folder and times to go by"
        );
        assert_eq!(
            found(Some("deleted")),
            None,
            "a conversation that is gone is not guessed at"
        );
    }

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
                agent("stale", None, false, 100),
                agent("new", None, false, 0),
            ],
        };
        let shown: Vec<(usize, &str)> = conversation
            .shown(5000, 600)
            .into_iter()
            .map(|(depth, agent)| (depth, agent.id.as_str()))
            .collect();
        assert_eq!(
            shown,
            [
                (0, "old"),
                (1, "d"),
                (0, "a"),
                (1, "b"),
                (0, "c"),
                (0, "new")
            ]
        );
        assert!(conversation.shown(5000, 0).is_empty(), "0 lists none");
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
