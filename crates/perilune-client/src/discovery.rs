use std::fs;
use std::path::Path;

use perilune_config::Paths;
use perilune_proto::{SessionId, SessionInfo};

use crate::{ClientError, Connection, Result};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionEntry {
    Live(SessionInfo),
    /// Nothing listens on the socket any more; its files can be removed.
    Stale(SessionId),
    /// Something answered but could not be used, for example a host from an older
    /// version or one too busy to reply. Never pruned, since its shell may still run.
    Unreachable {
        id: SessionId,
        reason: String,
    },
}

/// Sessions are just sockets in the private sessions directory; each one is probed.
pub fn list_sessions(paths: &Paths) -> Result<Vec<SessionEntry>> {
    let dir = paths.private_run_dir()?;
    let mut entries: Vec<SessionEntry> = socket_ids(dir)?
        .into_iter()
        .map(|id| match Connection::open(paths, id) {
            Ok(connection) => SessionEntry::Live(connection.info().clone()),
            Err(ClientError::NotRunning(_)) => SessionEntry::Stale(id),
            Err(err) => SessionEntry::Unreachable {
                id,
                reason: err.to_string(),
            },
        })
        .collect();
    entries.sort_by_key(|entry| match entry {
        SessionEntry::Live(info) => (0, info.created_unix),
        SessionEntry::Unreachable { .. } => (1, 0),
        SessionEntry::Stale(_) => (2, 0),
    });
    Ok(entries)
}

pub fn live_sessions(paths: &Paths) -> Result<Vec<SessionInfo>> {
    Ok(list_sessions(paths)?
        .into_iter()
        .filter_map(|entry| match entry {
            SessionEntry::Live(info) => Some(info),
            SessionEntry::Stale(_) | SessionEntry::Unreachable { .. } => None,
        })
        .collect())
}

/// Removes files left behind by hosts that died without cleaning up.
pub fn prune_stale(paths: &Paths) -> Result<Vec<SessionId>> {
    let mut removed = Vec::new();
    for entry in list_sessions(paths)? {
        if let SessionEntry::Stale(id) = entry {
            for path in [
                paths.socket_path(id.as_str()),
                paths.env_path(id.as_str()),
                paths.host_log_path(id.as_str()),
                paths.agent_status_path(id.as_str()),
            ] {
                match fs::remove_file(&path) {
                    Ok(()) => {}
                    Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                    Err(err) => return Err(ClientError::Io(err)),
                }
            }
            removed.push(id);
        }
    }
    Ok(removed)
}

fn socket_ids(dir: &Path) -> Result<Vec<SessionId>> {
    let mut ids = Vec::new();
    for entry in fs::read_dir(dir)? {
        let name = entry?.file_name();
        let Some(stem) = name.to_str().and_then(|name| name.strip_suffix(".sock")) else {
            continue;
        };
        if let Ok(id) = stem.parse() {
            ids.push(id);
        }
    }
    Ok(ids)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_well_formed_socket_names_count() {
        let dir = tempfile::tempdir().unwrap();
        for name in [
            "abcdefgh.sock",
            "abcdefgh.env",
            "bad.sock",
            "../x.sock",
            "zzzzzzzz.sock",
        ] {
            fs::write(dir.path().join(name.replace("../", "")), "").unwrap();
        }
        let mut ids = socket_ids(dir.path()).unwrap();
        ids.sort();
        let names: Vec<_> = ids.iter().map(|id| id.to_string()).collect();
        assert_eq!(names, vec!["abcdefgh", "zzzzzzzz"]);
    }
}
