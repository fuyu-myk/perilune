//! The conversation behind an agent: its harness's session and transcript, and for
//! Claude Code its subagents.

use std::path::{Path, PathBuf};

use perilune_client::claude::{self, Subagent};
use perilune_client::{ExternalAgent, Harness, Homes, codex, gemini};
use perilune_proto::{AgentRun, AgentStatus};

/// A subagent whose transcript changed this recently counts as working.
const BUSY_SECS: u64 = 30;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Conversation {
    pub harness: Harness,
    pub id: String,
    pub transcript: PathBuf,
    pub subagents: Vec<Subagent>,
}

impl Conversation {
    /// Claude Code conversation `id`, reusing what `known` found when it is the same one.
    fn claude(
        id: String,
        cwd: Option<&str>,
        home: &Path,
        known: Option<&Conversation>,
    ) -> Option<Self> {
        if let Some(known) = known.filter(|known| known.id == id) {
            return Some(Self {
                harness: Harness::Claude,
                subagents: claude::subagents_after(&known.transcript, &known.subagents),
                id,
                transcript: known.transcript.clone(),
            });
        }
        let transcript = claude::transcript_of(home, &id, cwd)?;
        Some(Self {
            harness: Harness::Claude,
            subagents: claude::subagents(&transcript),
            id,
            transcript,
        })
    }

    /// A conversation in a harness that keeps no subagents of its own.
    fn without_subagents(harness: Harness, (id, transcript): (String, PathBuf)) -> Self {
        Self {
            harness,
            id,
            transcript,
            subagents: Vec::new(),
        }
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

/// An agent's conversation, when its harness's are read; `known` is what was found last
/// time.
pub fn of_session(
    homes: &Homes,
    status: &AgentStatus,
    known: Option<&Conversation>,
) -> Option<Conversation> {
    let harness = Harness::of(&status.program)?;
    let home = homes.of(harness)?;
    if harness == Harness::Claude {
        let session = claude::session_of(home, status.pid?, 0)?;
        let cwd = session.cwd.as_deref().or(status.cwd.as_deref());
        return Conversation::claude(session.id.clone(), cwd, home, known);
    }
    running(
        harness,
        home,
        status.cwd.as_deref()?,
        status.started_unix,
        known,
    )
}

pub fn of_elsewhere(
    homes: &Homes,
    agent: &ExternalAgent,
    known: Option<&Conversation>,
) -> Option<Conversation> {
    let harness = Harness::of(&agent.program)?;
    let home = homes.of(harness)?;
    let cwd = agent.cwd.as_deref().and_then(Path::to_str);
    if harness == Harness::Claude {
        let session = claude::session_of(home, agent.pid, agent.started_unix)?;
        let cwd = session.cwd.as_deref().or(cwd);
        return Conversation::claude(session.id.clone(), cwd, home, known);
    }
    running(harness, home, cwd?, agent.started_unix, known)
}

/// The session a Codex or Gemini agent in `cwd` started at `started_unix` is in, found by
/// folder and time since neither says which process writes it; the one `known` stays
/// while it still fits.
fn running(
    harness: Harness,
    home: &Path,
    cwd: &str,
    started_unix: u64,
    known: Option<&Conversation>,
) -> Option<Conversation> {
    let known = known
        .filter(|known| known.harness == harness)
        .map(|known| known.id.as_str());
    let found = match harness {
        Harness::Codex => codex::session_of(home, cwd, started_unix, known),
        Harness::Gemini => gemini::session_of(home, cwd, started_unix, known),
        Harness::Claude => None,
    }?;
    Some(Conversation::without_subagents(harness, found))
}

/// The conversation an ended run was last in: as its host recorded it for Claude Code,
/// else by folder and times.
pub fn of_finished(homes: &Homes, run: &AgentRun) -> Option<Conversation> {
    let harness = Harness::of(&run.program)?;
    let home = homes.of(harness)?;
    let cwd = run.cwd.as_deref()?;
    let (start, end) = (run.started_unix, run.ended_unix);
    match harness {
        Harness::Claude => {
            if let Some(id) = &run.conversation {
                return Conversation::claude(id.clone(), Some(cwd), home, None);
            }
            // Older hosts leave only the folder and times, which another agent there may
            // share.
            let (id, transcript) = claude::ended_in(home, cwd, start, end)?;
            Some(Conversation {
                harness,
                subagents: claude::subagents(&transcript),
                id,
                transcript,
            })
        }
        Harness::Codex => codex::ended_in(home, cwd, start, end)
            .map(|found| Conversation::without_subagents(harness, found)),
        Harness::Gemini => gemini::ended_in(home, cwd, start, end)
            .map(|found| Conversation::without_subagents(harness, found)),
    }
}

pub fn resumable(program: &str) -> bool {
    Harness::of(program).is_some()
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
            let Entry::Finished(run) = fixtures::finished(claude::PROGRAM) else {
                unreachable!("the fixture is a finished run")
            };
            let run = AgentRun {
                conversation: conversation.map(str::to_owned),
                ..run
            };
            let homes = Homes {
                claude: Some(home.path().to_owned()),
                ..Homes::default()
            };
            of_finished(&homes, &run).map(|found| found.id)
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
            harness: Harness::Claude,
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
