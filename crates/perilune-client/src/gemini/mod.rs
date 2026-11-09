//! What Gemini CLI writes about its chats, read to show what an agent is doing. Each
//! project folder keeps its chats as JSONL files that only grow; nothing ties a process
//! to its chat, so it is found by folder and time. Read as of Gemini CLI 0.67.

mod chat;

use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use serde_json::Value;

pub(crate) use chat::{Change, Chat};

use crate::chat::{
    Found, is_plain_file, is_plain_id, modified_unix, pick, read_capped, same_dir, str_of, unix_of,
};

/// The program name Gemini CLI runs as.
pub const PROGRAM: &str = "gemini";
/// The two clocks are read at different moments and rounded differently.
const SLACK_SECS: u64 = 2;
/// How long before an agent was noticed it may have started: hosts look once a second,
/// and a session can be written while the program starts.
const START_SLACK_SECS: u64 = 10;
/// Enough of a chat's start for its first line, and of its end for its last update.
const HEAD_BYTES: u64 = 64 << 10;
const TAIL_BYTES: u64 = 64 << 10;
/// More than any project list or marker file needs.
const REGISTRY_BYTES: u64 = 4 << 20;
const SMALL_FILE_BYTES: u64 = 64 << 10;

/// Where Gemini CLI keeps its state: `.gemini` in `$GEMINI_CLI_HOME`, else in `$HOME`.
pub fn home() -> Option<PathBuf> {
    ["GEMINI_CLI_HOME", "HOME"]
        .into_iter()
        .find_map(|key| std::env::var_os(key).filter(|dir| !dir.is_empty()))
        .map(|dir| PathBuf::from(dir).join(".gemini"))
}

/// The folder Gemini CLI keeps `cwd`'s chats in: the one `projects.json` names, else
/// whichever folder's `.project_root` holds `cwd`.
pub fn project_dir(home: &Path, cwd: &str) -> Option<PathBuf> {
    let tmp = home.join("tmp");
    let marked = |dir: &Path| {
        read_capped(&dir.join(".project_root"), SMALL_FILE_BYTES)
            .is_some_and(|root| same_dir(String::from_utf8_lossy(&root).trim(), cwd))
    };
    let registered = read_capped(&home.join("projects.json"), REGISTRY_BYTES)
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .and_then(|registry| {
            let projects = registry.get("projects")?.as_object()?;
            projects
                .iter()
                .find(|(root, _)| same_dir(root, cwd))
                .and_then(|(_, slug)| slug.as_str().filter(|slug| is_plain_id(slug)))
                .map(|slug| tmp.join(slug))
        })
        .filter(|dir| marked(dir));
    registered.or_else(|| {
        std::fs::read_dir(&tmp)
            .ok()?
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .find(|dir| marked(dir))
    })
}

/// The chat a Gemini CLI process in `cwd`, started at `started_unix`, is in, among those
/// updated since then; `known` is the one shown so far.
pub fn session_of(
    home: &Path,
    cwd: &str,
    started_unix: u64,
    known: Option<&str>,
) -> Option<(String, PathBuf)> {
    let from = started_unix.saturating_sub(START_SLACK_SECS);
    let found = chats_in(home, cwd, from, u64::MAX);
    pick(found, started_unix, START_SLACK_SECS, known)
}

/// The chat an agent that ran in `cwd` between `from_unix` and `to_unix` was in.
pub fn ended_in(home: &Path, cwd: &str, from_unix: u64, to_unix: u64) -> Option<(String, PathBuf)> {
    let found = chats_in(
        home,
        cwd,
        from_unix.saturating_sub(SLACK_SECS),
        to_unix.saturating_add(SLACK_SECS),
    );
    pick(found, from_unix, SLACK_SECS, None)
}

/// The main chats in `cwd`'s project updated between the two times.
fn chats_in(home: &Path, cwd: &str, from_unix: u64, to_unix: u64) -> Vec<Found> {
    let Some(dir) = project_dir(home, cwd) else {
        return Vec::new();
    };
    let Ok(entries) = std::fs::read_dir(dir.join("chats")) else {
        return Vec::new();
    };
    entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with("session-") && name.ends_with(".jsonl"))
        })
        // A file is written no earlier than the update it records, so one last written
        // before the window holds no update in it.
        .filter(|path| modified_unix(path).is_some_and(|at| at + SLACK_SECS >= from_unix))
        .filter_map(|path| {
            let (id, started_unix, updated) = summary(&path)?;
            (from_unix..=to_unix).contains(&updated).then_some(Found {
                id,
                path,
                started_unix,
                written_unix: updated,
            })
        })
        .collect()
}

/// A main chat's id, when it began, and when it was last updated: the last `lastUpdated`
/// written, which a summary added later leaves alone, unlike the file's own time.
fn summary(path: &Path) -> Option<(String, Option<u64>, u64)> {
    if !is_plain_file(path) {
        return None;
    }
    let mut file = File::open(path).ok()?;
    let mut first = Vec::new();
    BufReader::new((&mut file).take(HEAD_BYTES))
        .read_until(b'\n', &mut first)
        .ok()?;
    let meta: Value = serde_json::from_slice(&first).ok()?;
    let id = str_of(&meta, "sessionId");
    if !is_plain_id(id) || str_of(&meta, "kind") == "subagent" {
        return None;
    }
    let len = file.metadata().ok()?.len();
    file.seek(SeekFrom::Start(len.saturating_sub(TAIL_BYTES)))
        .ok()?;
    let mut tail = Vec::new();
    file.take(TAIL_BYTES).read_to_end(&mut tail).ok()?;
    let started = unix_of(str_of(&meta, "startTime"));
    let updated = tail
        .split(|byte| *byte == b'\n')
        .rev()
        .filter_map(|line| serde_json::from_slice::<Value>(line).ok())
        .find_map(|line| {
            let set = line.get("$set").unwrap_or(&line);
            set.get("lastUpdated")
                .and_then(Value::as_str)
                .and_then(unix_of)
        })
        .or_else(|| unix_of(str_of(&meta, "lastUpdated")))
        .or(started)?;
    Some((id.to_owned(), started, updated))
}

/// The command that resumes chat `id`, run in its project folder.
pub fn resume_command(id: &str) -> Option<String> {
    is_plain_id(id).then(|| format!("{PROGRAM} --resume {id}"))
}

#[cfg(test)]
mod tests;
