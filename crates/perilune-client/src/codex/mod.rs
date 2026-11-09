//! What the Codex CLI writes about its sessions, read to show what an agent is doing.
//! Each session is a JSONL file under `sessions/YYYY/MM/DD/` that only grows; nothing
//! ties a process to its session, so it is found by folder and time. Read as of Codex
//! 0.167, back to the files 0.32 wrote.

mod record;

use std::fs::File;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};

use serde_json::Value;

pub(crate) use record::parse;

use crate::chat::{is_plain_id, modified_unix, same_dir, str_of};

/// The program name the Codex CLI runs as.
pub const PROGRAM: &str = "codex";
/// The two clocks are read at different moments and rounded differently.
const SLACK_SECS: u64 = 2;
/// How long before an agent was noticed it may have started: hosts look once a second,
/// and a session can be written while the program starts.
const START_SLACK_SECS: u64 = 10;
/// A session's first line carries the whole system prompt, so it can be long.
const HEAD_BYTES: u64 = 1 << 20;

/// Where Codex keeps its state: `$CODEX_HOME`, else `~/.codex`.
pub fn home() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("CODEX_HOME").filter(|dir| !dir.is_empty()) {
        return Some(PathBuf::from(dir));
    }
    std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".codex"))
}

/// The session a Codex process in `cwd`, started at `started_unix`, is in: the one in
/// that folder written last since then. A new session has no file until its first prompt.
pub fn session_of(home: &Path, cwd: &str, started_unix: u64) -> Option<(String, PathBuf)> {
    latest(
        home,
        cwd,
        started_unix.saturating_sub(START_SLACK_SECS),
        u64::MAX,
    )
}

/// The session last written in `cwd` between `from_unix` and `to_unix`, for an agent that
/// has ended.
pub fn ended_in(home: &Path, cwd: &str, from_unix: u64, to_unix: u64) -> Option<(String, PathBuf)> {
    latest(
        home,
        cwd,
        from_unix.saturating_sub(SLACK_SECS),
        to_unix.saturating_add(SLACK_SECS),
    )
}

fn latest(home: &Path, cwd: &str, from_unix: u64, to_unix: u64) -> Option<(String, PathBuf)> {
    session_files(&home.join("sessions"))
        .into_iter()
        .filter_map(|path| Some((modified_unix(&path)?, path)))
        .filter(|(at, _)| (from_unix..=to_unix).contains(at))
        .filter_map(|(at, path)| Some((at, root_session_in(&path, cwd)?, path)))
        .max_by_key(|(at, _, _)| *at)
        .map(|(_, id, path)| (id, path))
}

/// Every `rollout-*.jsonl` under `sessions/YYYY/MM/DD/`.
fn session_files(sessions: &Path) -> Vec<PathBuf> {
    let children = |dir: &Path| -> Vec<PathBuf> {
        std::fs::read_dir(dir)
            .map(|entries| {
                entries
                    .filter_map(Result::ok)
                    .map(|entry| entry.path())
                    .collect()
            })
            .unwrap_or_default()
    };
    children(sessions)
        .iter()
        .flat_map(|year| children(year))
        .flat_map(|month| children(&month))
        .flat_map(|day| children(&day))
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with("rollout-") && name.ends_with(".jsonl"))
        })
        .collect()
}

/// The session's id when it was started in `cwd` by a person, not by another agent, a
/// review or Codex itself.
fn root_session_in(path: &Path, cwd: &str) -> Option<String> {
    let mut first = Vec::new();
    BufReader::new(File::open(path).ok()?.take(HEAD_BYTES))
        .read_until(b'\n', &mut first)
        .ok()?;
    let line: Value = serde_json::from_slice(&first).ok()?;
    if str_of(&line, "type") != "session_meta" {
        return None;
    }
    let meta = line.get("payload")?;
    let started_by_person = meta.get("parent_thread_id").is_none()
        && str_of(meta, "thread_source") != "subagent"
        && meta.get("source").is_none_or(Value::is_string);
    let id = str_of(meta, "id");
    (started_by_person && is_plain_id(id) && same_dir(str_of(meta, "cwd"), cwd))
        .then(|| id.to_owned())
}

/// The command that resumes session `id`.
pub fn resume_command(id: &str) -> Option<String> {
    is_plain_id(id).then(|| format!("{PROGRAM} resume {id}"))
}

#[cfg(test)]
mod tests;
