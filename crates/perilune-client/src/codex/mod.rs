//! What the Codex CLI writes about its sessions, read to show what an agent is doing.
//! Each session is a JSONL file under `sessions/YYYY/MM/DD/` that only grows; nothing
//! ties a process to its session, so it is found by folder and time. Read as of Codex
//! 0.167, back to the files 0.32 wrote.

mod record;

use std::collections::HashMap;
use std::fs::File;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use serde_json::Value;

pub(crate) use record::parse;

use crate::chat::{
    Found, is_plain_file, is_plain_id, modified_unix, pick, same_dir, str_of, unix_of,
};

/// The program name the Codex CLI runs as.
pub const PROGRAM: &str = "codex";
/// The two clocks are read at different moments and rounded differently.
const SLACK_SECS: u64 = 2;
/// How long before an agent was noticed it may have started: hosts look once a second,
/// and a session can be written while the program starts.
const START_SLACK_SECS: u64 = 10;
/// A session's first line carries the whole system prompt, so it can be long.
const HEAD_BYTES: u64 = 1 << 20;
/// A walk of `sessions/` looks at every file, so one serves the refreshes that follow
/// for this long.
const WALK_EVERY: Duration = Duration::from_secs(5);
/// First lines kept; past this many the cache starts again.
const MAX_HEADS: usize = 1000;

/// The session files under one `sessions/` folder and when each was last written.
struct Walk {
    dir: PathBuf,
    at: Instant,
    files: Vec<(PathBuf, u64)>,
}

/// What a session's first line says, which never changes once written.
#[derive(Debug, Clone)]
struct Head {
    id: String,
    cwd: String,
    started_unix: Option<u64>,
    /// Started by a person, not by another agent, a review or Codex itself.
    by_person: bool,
}

static WALK: Mutex<Option<Walk>> = Mutex::new(None);
static HEADS: Mutex<Option<HashMap<PathBuf, Head>>> = Mutex::new(None);

/// Where Codex keeps its state: `$CODEX_HOME`, else `~/.codex`.
pub fn home() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("CODEX_HOME").filter(|dir| !dir.is_empty()) {
        return Some(PathBuf::from(dir));
    }
    std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".codex"))
}

/// The session a Codex process in `cwd`, started at `started_unix`, is in, among those
/// written since then; `known` is the one shown so far. A new session has no file until
/// its first prompt.
pub fn session_of(
    home: &Path,
    cwd: &str,
    started_unix: u64,
    known: Option<&str>,
) -> Option<(String, PathBuf)> {
    let from = started_unix.saturating_sub(START_SLACK_SECS);
    let found = sessions_in(home, cwd, from, u64::MAX);
    pick(found, started_unix, START_SLACK_SECS, known)
}

/// The session an agent that ran in `cwd` between `from_unix` and `to_unix` was in.
pub fn ended_in(home: &Path, cwd: &str, from_unix: u64, to_unix: u64) -> Option<(String, PathBuf)> {
    let found = sessions_in(
        home,
        cwd,
        from_unix.saturating_sub(SLACK_SECS),
        to_unix.saturating_add(SLACK_SECS),
    );
    pick(found, from_unix, SLACK_SECS, None)
}

/// The sessions people started in `cwd` that were written between the two times.
fn sessions_in(home: &Path, cwd: &str, from_unix: u64, to_unix: u64) -> Vec<Found> {
    written(&home.join("sessions"))
        .into_iter()
        .filter(|(_, at)| (from_unix..=to_unix).contains(at))
        .filter_map(|(path, written_unix)| {
            let head = head_of(&path)?;
            (head.by_person && same_dir(&head.cwd, cwd)).then_some(Found {
                id: head.id,
                path,
                started_unix: head.started_unix,
                written_unix,
            })
        })
        .collect()
}

/// Every session file and when it was last written, from a walk at most `WALK_EVERY` old.
fn written(sessions: &Path) -> Vec<(PathBuf, u64)> {
    let mut walk = WALK.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(walk) = walk
        .as_ref()
        .filter(|walk| walk.dir == sessions && walk.at.elapsed() < WALK_EVERY)
    {
        return walk.files.clone();
    }
    let files: Vec<(PathBuf, u64)> = session_files(sessions)
        .into_iter()
        .filter_map(|path| Some((modified_unix(&path)?, path)))
        .map(|(at, path)| (path, at))
        .collect();
    *walk = Some(Walk {
        dir: sessions.to_owned(),
        at: Instant::now(),
        files: files.clone(),
    });
    files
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

/// A session's first line, read once; one not yet whole is read again next time.
fn head_of(path: &Path) -> Option<Head> {
    let mut heads = HEADS.lock().unwrap_or_else(PoisonError::into_inner);
    let heads = heads.get_or_insert_with(HashMap::new);
    if let Some(head) = heads.get(path) {
        return Some(head.clone());
    }
    let head = read_head(path)?;
    if heads.len() >= MAX_HEADS {
        heads.clear();
    }
    heads.insert(path.to_owned(), head.clone());
    Some(head)
}

fn read_head(path: &Path) -> Option<Head> {
    if !is_plain_file(path) {
        return None;
    }
    let mut first = Vec::new();
    BufReader::new(File::open(path).ok()?.take(HEAD_BYTES))
        .read_until(b'\n', &mut first)
        .ok()?;
    let line: Value = serde_json::from_slice(&first).ok()?;
    if str_of(&line, "type") != "session_meta" {
        return None;
    }
    let meta = line.get("payload")?;
    let id = str_of(meta, "id");
    if !is_plain_id(id) {
        return None;
    }
    Some(Head {
        id: id.to_owned(),
        cwd: str_of(meta, "cwd").to_owned(),
        started_unix: unix_of(str_of(meta, "timestamp")),
        by_person: meta.get("parent_thread_id").is_none()
            && str_of(meta, "thread_source") != "subagent"
            && meta.get("source").is_none_or(Value::is_string),
    })
}

/// The command that resumes session `id`.
pub fn resume_command(id: &str) -> Option<String> {
    is_plain_id(id).then(|| format!("{PROGRAM} resume {id}"))
}

#[cfg(test)]
mod tests;
