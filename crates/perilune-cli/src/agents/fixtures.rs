//! Agents for tests.

use std::path::PathBuf;

use perilune_client::ExternalAgent;
use perilune_client::claude::Subagent;
use perilune_proto::{AgentRun, AgentState, AgentStatus, SessionId, SessionInfo};

use super::conversation::Conversation;
use super::{Entry, InSession, Outside};

pub fn session_id() -> SessionId {
    "abcdefgh".parse().expect("a session id")
}

pub fn in_session(state: AgentState) -> Entry {
    Entry::Session(InSession {
        session: SessionInfo {
            id: session_id(),
            name: Some("parser".parse().expect("a session name")),
            host_pid: 1,
            shell_pid: 2,
            cwd: None,
            title: None,
            created_unix: 0,
            attached: false,
            foreground: None,
        },
        status: AgentStatus {
            program: "claude".into(),
            state,
            task: Some("Review".into()),
            message: None,
            cwd: Some("/work/perilune".into()),
            started_unix: 0,
            since_unix: 0,
            pid: Some(4321),
        },
        branch: None,
        conversation: None,
    })
}

pub fn finished(program: &str) -> Entry {
    Entry::Finished(AgentRun {
        program: program.into(),
        session: "abcdefgh".into(),
        session_name: Some("parser".into()),
        task: Some("Refactor the parser".into()),
        cwd: Some("/work/perilune".into()),
        branch: Some("main".into()),
        started_unix: 0,
        ended_unix: 60,
        exit_code: Some(0),
        last_lines: Vec::new(),
        conversation: None,
    })
}

pub fn elsewhere() -> Entry {
    Entry::Elsewhere(Outside {
        agent: ExternalAgent {
            program: "claude".into(),
            pid: 777,
            cwd: None,
            started_unix: 50,
            app: Some("Visual Studio Code".into()),
            activity: None,
        },
        branch: None,
        conversation: None,
    })
}

pub fn subagent(id: &str, background: bool, finished: bool, active_unix: u64) -> Subagent {
    Subagent {
        id: id.into(),
        kind: Some("Explore".into()),
        description: Some("Find the parser".into()),
        tool_use: Some(format!("toolu_{id}")),
        parent: None,
        background,
        finished,
        transcript: PathBuf::from(format!("/nowhere/agent-{id}.jsonl")),
        active_unix,
    }
}

pub fn conversation(subagents: Vec<Subagent>) -> Conversation {
    Conversation {
        harness: perilune_client::Harness::Claude,
        id: "cb5c-37".into(),
        transcript: PathBuf::from("/nowhere/cb5c-37.jsonl"),
        subagents,
    }
}
