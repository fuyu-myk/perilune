//! The subagents a conversation started, from the metadata Claude Code keeps beside each
//! one's transcript in `<session>/subagents/`.

use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use serde_json::Value;

use crate::chat::is_plain_id;

const META: &str = ".meta.json";
const PREFIX: &str = "agent-";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Subagent {
    pub id: String,
    /// Its kind, such as "Explore" or "general-purpose".
    pub kind: Option<String>,
    pub description: Option<String>,
    /// The parent's tool call that started it.
    pub tool_use: Option<String>,
    /// The subagent that started it, when it was not the conversation itself.
    pub parent: Option<String>,
    /// Started to run on its own while the parent went on.
    pub background: bool,
    pub finished: bool,
    pub transcript: PathBuf,
    /// When its transcript last changed.
    pub active_unix: u64,
}

/// The subagents of the conversation in `transcript`, oldest first.
pub fn subagents(transcript: &Path) -> Vec<Subagent> {
    subagents_after(transcript, &[])
}

/// Like [`subagents`], reusing those in `known` that had finished, since a finished
/// subagent no longer changes; only new and running ones are read again.
pub fn subagents_after(transcript: &Path, known: &[Subagent]) -> Vec<Subagent> {
    let Some(stem) = transcript.file_stem() else {
        return Vec::new();
    };
    let dir = transcript.with_file_name(stem).join("subagents");
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut found: Vec<Subagent> = entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            let id = name.strip_prefix(PREFIX)?.strip_suffix(META)?;
            if let Some(done) = known.iter().find(|agent| agent.id == id && agent.finished) {
                return Some(done.clone());
            }
            is_plain_id(id).then(|| read(&dir, id))?
        })
        .collect();
    found.sort_by(|a, b| a.active_unix.cmp(&b.active_unix).then(a.id.cmp(&b.id)));
    found
}

fn read(dir: &Path, id: &str) -> Option<Subagent> {
    let meta: Value =
        serde_json::from_slice(&std::fs::read(dir.join(format!("{PREFIX}{id}{META}"))).ok()?)
            .ok()?;
    let text = |key: &str| {
        meta.get(key)
            .and_then(Value::as_str)
            .filter(|text| !text.is_empty())
            .map(str::to_owned)
    };
    let transcript = dir.join(format!("{PREFIX}{id}.jsonl"));
    let active_unix = std::fs::metadata(&transcript)
        .and_then(|meta| meta.modified())
        .ok()
        .and_then(|modified| modified.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |elapsed| elapsed.as_secs());
    Some(Subagent {
        id: id.to_owned(),
        kind: text("agentType"),
        description: text("description"),
        tool_use: text("toolUseId"),
        parent: text("parentAgentId").filter(|parent| is_plain_id(parent)),
        background: text("requestShape").as_deref() == Some("background"),
        finished: meta.get("finished").and_then(Value::as_bool) == Some(true),
        transcript,
        active_unix,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subagents_are_read_from_their_metadata() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let transcript = dir.path().join("cb5c.jsonl");
        let subagents_dir = dir.path().join("cb5c").join("subagents");
        std::fs::create_dir_all(&subagents_dir).expect("a subagents dir");
        let write = |name: &str, body: &str| {
            std::fs::write(subagents_dir.join(name), body).expect("a file");
        };
        write(
            "agent-a1.meta.json",
            r#"{"agentType":"Explore","description":"Find it","toolUseId":"toolu_1",
                "requestShape":"background","finished":false}"#,
        );
        write("agent-a1.jsonl", "");
        write(
            "agent-a2.meta.json",
            r#"{"agentType":"rust-reviewer","parentAgentId":"a1","requestShape":"foreground",
                "finished":true}"#,
        );
        write("agent-..%2f.meta.json", "{}");
        write("notes.txt", "");
        let found = subagents(&transcript);
        assert_eq!(found.len(), 2, "{found:?}");
        let explore = found.iter().find(|agent| agent.id == "a1").expect("a1");
        assert_eq!(explore.kind.as_deref(), Some("Explore"));
        assert_eq!(explore.tool_use.as_deref(), Some("toolu_1"));
        assert!(explore.background && !explore.finished);
        assert!(explore.active_unix > 0);
        let reviewer = found.iter().find(|agent| agent.id == "a2").expect("a2");
        assert_eq!(reviewer.parent.as_deref(), Some("a1"));
        assert!(!reviewer.background && reviewer.finished);
        assert_eq!(reviewer.active_unix, 0, "no transcript yet");
    }

    #[test]
    fn finished_subagents_are_not_read_again() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let transcript = dir.path().join("s.jsonl");
        let subagents_dir = dir.path().join("s").join("subagents");
        std::fs::create_dir_all(&subagents_dir).expect("a subagents dir");
        let meta = subagents_dir.join("agent-a1.meta.json");
        std::fs::write(&meta, r#"{"description":"Old","finished":true}"#).expect("a file");
        let known = subagents(&transcript);
        std::fs::write(&meta, r#"{"description":"New","finished":true}"#).expect("a file");
        let again = subagents_after(&transcript, &known);
        assert_eq!(again[0].description.as_deref(), Some("Old"));
        assert_eq!(
            subagents(&transcript)[0].description.as_deref(),
            Some("New")
        );
    }

    #[test]
    fn a_conversation_without_subagents_has_none() {
        let dir = tempfile::tempdir().expect("a temp dir");
        assert!(subagents(&dir.path().join("x.jsonl")).is_empty());
    }
}
