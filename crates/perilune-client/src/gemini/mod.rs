//! What Gemini CLI writes about its chats, read to show what an agent is doing. Each
//! project folder keeps its chats as JSONL files that only grow; nothing ties a process
//! to its chat, so it is found by folder and time. Read as of Gemini CLI 0.67.

mod chat;

use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use serde_json::Value;

pub(crate) use chat::{Change, Chat};

use crate::chat::{is_plain_id, str_of, unix_of};

/// The program name Gemini CLI runs as.
pub const PROGRAM: &str = "gemini";
/// The two clocks are read at different moments and rounded differently.
const SLACK_SECS: u64 = 2;
/// Enough of a chat's start for its first line, and of its end for its last update.
const HEAD_BYTES: u64 = 64 << 10;
const TAIL_BYTES: u64 = 64 << 10;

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
        std::fs::read_to_string(dir.join(".project_root"))
            .is_ok_and(|root| same_dir(root.trim(), cwd))
    };
    let registered = std::fs::read(home.join("projects.json"))
        .ok()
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

/// The chat a Gemini CLI process in `cwd`, started at `started_unix`, is in: the one
/// updated last since then.
pub fn session_of(home: &Path, cwd: &str, started_unix: u64) -> Option<(String, PathBuf)> {
    latest(home, cwd, started_unix.saturating_sub(SLACK_SECS), u64::MAX)
}

/// The chat last updated in `cwd` between `from_unix` and `to_unix`, for an agent that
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
    std::fs::read_dir(project_dir(home, cwd)?.join("chats"))
        .ok()?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with("session-") && name.ends_with(".jsonl"))
        })
        .filter_map(|path| {
            let (id, updated) = summary(&path)?;
            (from_unix..=to_unix)
                .contains(&updated)
                .then_some((updated, id, path))
        })
        .max_by_key(|(updated, _, _)| *updated)
        .map(|(_, id, path)| (id, path))
}

/// A main chat's id and when it was last updated: the last `lastUpdated` written, which
/// a summary added later leaves alone, unlike the file's own time.
fn summary(path: &Path) -> Option<(String, u64)> {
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
    file.read_to_end(&mut tail).ok()?;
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
        .or_else(|| {
            ["lastUpdated", "startTime"]
                .into_iter()
                .find_map(|key| unix_of(str_of(&meta, key)))
        })?;
    Some((id.to_owned(), updated))
}

/// Whether two paths name the same folder, however each was written.
fn same_dir(a: &str, b: &str) -> bool {
    let trimmed = |path: &str| path.trim_end_matches('/').to_owned();
    trimmed(a) == trimmed(b)
        || std::fs::canonicalize(a)
            .ok()
            .zip(std::fs::canonicalize(b).ok())
            .is_some_and(|(a, b)| a == b)
}

/// The command that resumes chat `id`, run in its project folder.
pub fn resume_command(id: &str) -> Option<String> {
    is_plain_id(id).then(|| format!("{PROGRAM} --resume {id}"))
}

#[cfg(test)]
mod tests;
