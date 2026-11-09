//! What Claude Code writes about its own sessions, read to show what an agent is doing.
//! The format is Claude Code's and undocumented, so every field is optional and anything
//! unexpected reads as unknown.

mod record;
mod subagents;
mod transcript;

use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use perilune_proto::AgentState;
use serde_json::Value;

pub use subagents::{Subagent, subagents, subagents_after};
pub use transcript::{Item, Output, ToolCall, Transcript};

/// The program name Claude Code runs as.
pub const PROGRAM: &str = "claude";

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

/// The folder Claude Code keeps a directory's conversations in: the path with everything
/// but letters and digits turned into dashes.
pub fn project_dir(home: &Path, cwd: &str) -> PathBuf {
    let name: String = cwd
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    home.join("projects").join(name)
}

/// Session `id`'s transcript: in the folder for `cwd` when it is there, else in whichever
/// project folder holds it.
pub fn transcript_of(home: &Path, id: &str, cwd: Option<&str>) -> Option<PathBuf> {
    if !is_session_id(id) {
        return None;
    }
    let file = format!("{id}.jsonl");
    if let Some(path) = cwd
        .map(|cwd| project_dir(home, cwd).join(&file))
        .filter(|path| path.is_file())
    {
        return Some(path);
    }
    std::fs::read_dir(home.join("projects"))
        .ok()?
        .filter_map(Result::ok)
        .map(|entry| entry.path().join(&file))
        .find(|path| path.is_file())
}

/// The conversation last written in `cwd` between `from_unix` and `to_unix`, for an agent
/// that has ended: its id and transcript.
pub fn ended_in(home: &Path, cwd: &str, from_unix: u64, to_unix: u64) -> Option<(String, PathBuf)> {
    let modified = |path: &Path| {
        std::fs::metadata(path)
            .and_then(|meta| meta.modified())
            .ok()
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
            .map(|elapsed| elapsed.as_secs())
    };
    std::fs::read_dir(project_dir(home, cwd))
        .ok()?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "jsonl"))
        .filter_map(|path| Some((modified(&path)?, path)))
        .filter(|(at, _)| (from_unix..=to_unix + START_SLACK_SECS).contains(at))
        .max_by_key(|(at, _)| *at)
        .and_then(|(_, path)| {
            let id = path.file_stem()?.to_str()?.to_owned();
            is_session_id(&id).then_some((id, path))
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
    fn transcripts_are_found_under_their_folder_or_any_other() {
        let home = tempfile::tempdir().expect("a temp dir");
        let dir = project_dir(home.path(), "/Users/me/my.app");
        assert!(dir.ends_with("projects/-Users-me-my-app"));
        std::fs::create_dir_all(&dir).expect("a project dir");
        std::fs::write(dir.join("s1.jsonl"), "").expect("a transcript");
        let moved = home.path().join("projects").join("-elsewhere");
        std::fs::create_dir_all(&moved).expect("another project dir");
        std::fs::write(moved.join("s2.jsonl"), "").expect("a transcript");
        assert_eq!(
            transcript_of(home.path(), "s1", Some("/Users/me/my.app")),
            Some(dir.join("s1.jsonl"))
        );
        assert_eq!(
            transcript_of(home.path(), "s2", Some("/Users/me/my.app")),
            Some(moved.join("s2.jsonl"))
        );
        assert_eq!(transcript_of(home.path(), "../s1", None), None);
        let now = std::time::SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("a clock after 1970")
            .as_secs();
        assert_eq!(
            ended_in(home.path(), "/Users/me/my.app", now - 60, now).map(|(id, _)| id),
            Some("s1".into())
        );
        assert_eq!(ended_in(home.path(), "/Users/me/my.app", 0, 10), None);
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
