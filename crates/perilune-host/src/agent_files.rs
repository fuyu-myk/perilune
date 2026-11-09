//! The files that show agents to everything else: a status file per session while an
//! agent runs there, and a history of finished agents that every session adds to.

use std::fs::{self, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::time::Duration;

use perilune_proto::{AgentRun, AgentStatus};
use rustix::fs::{FlockOperation, flock};

use crate::files::write_private;

/// Once the history grows past this, runs older than the history window are dropped.
const TRIM_AT: u64 = 256 * 1024;

/// Writes the status, or removes the file when no agent runs.
pub fn write_status(path: &Path, status: Option<&AgentStatus>) {
    let written = match status {
        Some(status) => serde_json::to_vec(status)
            .map_err(io::Error::other)
            .and_then(|json| write_private(path, &json)),
        None => match fs::remove_file(path) {
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
            removed => removed,
        },
    };
    if let Err(err) = written {
        eprintln!("perilune-host: could not update {}: {err}", path.display());
    }
}

/// Adds a finished agent to the history, one JSON object per line.
pub fn record_run(path: &Path, run: &AgentRun, keep: Duration) -> io::Result<()> {
    let mut file = OpenOptions::new()
        .read(true)
        .append(true)
        .create(true)
        .mode(0o600)
        .open(path)?;
    // Every session writes here, so a trim must not lose a run another adds meanwhile.
    flock(&file, FlockOperation::LockExclusive)?;
    if file.metadata()?.len() > TRIM_AT {
        let mut text = String::new();
        file.read_to_string(&mut text)?;
        let cutoff = run.ended_unix.saturating_sub(keep.as_secs());
        let kept: String = text
            .lines()
            .filter(|line| {
                serde_json::from_str::<AgentRun>(line).is_ok_and(|run| run.ended_unix >= cutoff)
            })
            .flat_map(|line| [line, "\n"])
            .collect();
        file.set_len(0)?;
        file.write_all(kept.as_bytes())?;
    }
    let mut line = serde_json::to_vec(run).map_err(io::Error::other)?;
    line.push(b'\n');
    file.write_all(&line)
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use perilune_proto::AgentState;

    use super::*;

    fn run(ended_unix: u64, task: &str) -> AgentRun {
        AgentRun {
            program: "claude".into(),
            session: "abcdefgh".into(),
            session_name: None,
            task: Some(task.into()),
            cwd: Some("/work".into()),
            branch: Some("main".into()),
            started_unix: ended_unix - 60,
            ended_unix,
            exit_code: Some(0),
            last_lines: vec!["done".into()],
            conversation: None,
        }
    }

    #[test]
    fn status_files_come_and_go_with_the_agent() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("abcdefgh.agent");
        let status = AgentStatus {
            program: "claude".into(),
            state: AgentState::NeedsInput,
            task: Some("Fix it".into()),
            message: None,
            cwd: None,
            started_unix: 1,
            since_unix: 2,
            pid: Some(3),
        };
        write_status(&path, Some(&status));
        let read: AgentStatus = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(read, status);
        let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        write_status(&path, None);
        assert!(!path.exists());
        write_status(&path, None);
    }

    #[test]
    fn the_history_keeps_recent_runs_once_it_grows() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("agents.jsonl");
        let day = Duration::from_secs(24 * 3600);
        let old = 1_000_000;
        let padding = "x".repeat(4_000);
        for _ in 0..70 {
            record_run(&path, &run(old, &padding), day).unwrap();
        }
        assert!(fs::metadata(&path).unwrap().len() > TRIM_AT);
        let now = old + 2 * 24 * 3600;
        record_run(&path, &run(now - 10, "recent"), day).unwrap();
        record_run(&path, &run(now, "newest"), day).unwrap();
        let tasks: Vec<String> = fs::read_to_string(&path)
            .unwrap()
            .lines()
            .map(|line| {
                serde_json::from_str::<AgentRun>(line)
                    .unwrap()
                    .task
                    .unwrap()
            })
            .collect();
        assert_eq!(tasks, ["recent", "newest"]);
    }
}
