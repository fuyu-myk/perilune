//! AI agents running in sessions. A host keeps its agent's status in a file beside its
//! socket and adds finished agents to a shared history, so listing them needs no
//! connection and works with hosts that predate it.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AgentState {
    /// Output is still coming.
    Working,
    /// The agent rang the bell or asked for a notification since you last typed.
    NeedsInput,
    /// Quiet, without asking for anything: usually done with its turn.
    Waiting,
}

/// The agent in the foreground of a session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentStatus {
    pub program: String,
    pub state: AgentState,
    /// From the title the agent sets.
    pub task: Option<String>,
    /// What the agent last asked a notification to say.
    pub message: Option<String>,
    pub cwd: Option<String>,
    pub started_unix: u64,
    /// When the agent entered its current state.
    pub since_unix: u64,
    /// The agent's process group, which its leader's pid names. Hosts that predate it
    /// leave it out.
    #[serde(default)]
    pub pid: Option<i32>,
}

/// An agent that has exited, as kept in the history.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentRun {
    pub program: String,
    pub session: String,
    pub session_name: Option<String>,
    pub task: Option<String>,
    pub cwd: Option<String>,
    pub branch: Option<String>,
    pub started_unix: u64,
    pub ended_unix: u64,
    pub exit_code: Option<i32>,
    /// The last lines on screen while the agent was at rest.
    pub last_lines: Vec<String>,
    /// The Claude Code conversation it was last in. Hosts that predate it leave it out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation: Option<String>,
}
