//! What Claude Code writes about its own sessions, read to show what an agent is doing.
//! The format is Claude Code's and undocumented, so every field is optional and anything
//! unexpected reads as unknown.

use std::path::{Path, PathBuf};

use perilune_proto::AgentState;
use serde_json::Value;

/// A session file written within this long before its process started still belongs to it:
/// the two clocks are read at different moments and rounded differently.
const START_SLACK_SECS: u64 = 2;
const MAX_ID_LEN: usize = 64;

/// Where Claude Code keeps its state: `$CLAUDE_CONFIG_DIR`, else `~/.claude`.
pub fn home() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("CLAUDE_CONFIG_DIR").filter(|dir| !dir.is_empty()) {
        return Some(PathBuf::from(dir));
    }
    std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".claude"))
}

/// What an agent is doing, and since when.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Activity {
    pub state: AgentState,
    pub since_unix: u64,
}

/// A running Claude Code process's session, from `sessions/<pid>.json`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClaudeSession {
    pub id: String,
    pub cwd: Option<String>,
    pub activity: Option<Activity>,
}

/// The session that process `pid`, started at `started_unix`, is running. A file left by
/// an earlier process with the same pid is ignored.
pub fn session_of(home: &Path, pid: i32, started_unix: u64) -> Option<ClaudeSession> {
    let path = home.join("sessions").join(format!("{pid}.json"));
    let value: Value = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
    if value.get("pid")?.as_i64()? != i64::from(pid) {
        return None;
    }
    let started = value
        .get("startedAt")
        .and_then(Value::as_u64)
        .map(|ms| ms / 1000);
    if started.is_some_and(|started| started + START_SLACK_SECS < started_unix) {
        return None;
    }
    let id = value
        .get("sessionId")?
        .as_str()
        .filter(|id| is_session_id(id))?
        .to_owned();
    let text = |key: &str| value.get(key).and_then(Value::as_str).map(str::to_owned);
    let state = match value.get("status").and_then(Value::as_str) {
        Some("busy" | "shell") => Some(AgentState::Working),
        Some("waiting") => Some(AgentState::NeedsInput),
        Some("idle") => Some(AgentState::Waiting),
        _ => None,
    };
    let since = ["statusUpdatedAt", "updatedAt"]
        .into_iter()
        .find_map(|key| value.get(key).and_then(Value::as_u64))
        .map(|ms| ms / 1000);
    Some(ClaudeSession {
        id,
        cwd: text("cwd"),
        activity: state
            .zip(since)
            .map(|(state, since_unix)| Activity { state, since_unix }),
    })
}

/// Session and agent ids name files, so only plain ones are accepted.
pub(crate) fn is_session_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_ID_LEN
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_session(home: &Path, pid: i32, body: &str) {
        let dir = home.join("sessions");
        std::fs::create_dir_all(&dir).expect("a sessions dir");
        std::fs::write(dir.join(format!("{pid}.json")), body).expect("a session file");
    }

    #[test]
    fn a_running_session_reads_with_its_state() {
        let home = tempfile::tempdir().expect("a temp dir");
        write_session(
            home.path(),
            42,
            r#"{"pid":42,"sessionId":"cb5c-37","cwd":"/work","startedAt":100000,
                "status":"idle","statusUpdatedAt":250000}"#,
        );
        assert_eq!(
            session_of(home.path(), 42, 99),
            Some(ClaudeSession {
                id: "cb5c-37".into(),
                cwd: Some("/work".into()),
                activity: Some(Activity {
                    state: AgentState::Waiting,
                    since_unix: 250,
                }),
            })
        );
    }

    #[test]
    fn busy_and_waiting_map_to_working_and_needs_input() {
        let home = tempfile::tempdir().expect("a temp dir");
        let state = |status: &str| {
            write_session(
                home.path(),
                7,
                &format!(r#"{{"pid":7,"sessionId":"s","status":"{status}","updatedAt":5000}}"#),
            );
            session_of(home.path(), 7, 0).and_then(|session| session.activity)
        };
        assert_eq!(state("busy").map(|a| a.state), Some(AgentState::Working));
        assert_eq!(
            state("waiting").map(|a| a.state),
            Some(AgentState::NeedsInput)
        );
        assert_eq!(state("napping"), None);
    }

    #[test]
    fn files_left_by_an_earlier_process_or_odd_ids_are_ignored() {
        let home = tempfile::tempdir().expect("a temp dir");
        write_session(
            home.path(),
            9,
            r#"{"pid":9,"sessionId":"old","startedAt":1000}"#,
        );
        assert_eq!(session_of(home.path(), 9, 500), None);
        write_session(home.path(), 9, r#"{"pid":9,"sessionId":"../etc"}"#);
        assert_eq!(session_of(home.path(), 9, 0), None);
        write_session(home.path(), 9, r#"{"pid":10,"sessionId":"s"}"#);
        assert_eq!(session_of(home.path(), 9, 0), None);
        assert_eq!(session_of(home.path(), 11, 0), None);
    }
}
