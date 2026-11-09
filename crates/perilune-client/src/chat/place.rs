//! Folders and files as harnesses record them, and choosing the session an agent is in.

use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

/// Whether two paths name the same folder, however each was written. An empty path names
/// none.
pub(crate) fn same_dir(a: &str, b: &str) -> bool {
    if a.trim().is_empty() || b.trim().is_empty() {
        return false;
    }
    let trimmed = |path: &str| path.trim_end_matches('/').to_owned();
    trimmed(a) == trimmed(b)
        || std::fs::canonicalize(a)
            .ok()
            .zip(std::fs::canonicalize(b).ok())
            .is_some_and(|(a, b)| a == b)
}

/// When a file was last written, in Unix seconds.
pub(crate) fn modified_unix(path: &Path) -> Option<u64> {
    std::fs::metadata(path)
        .and_then(|meta| meta.modified())
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|elapsed| elapsed.as_secs())
}

/// Whether `path` is a plain file, not a link, a pipe or a device that could block or
/// never end when read.
pub(crate) fn is_plain_file(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|meta| meta.is_file())
}

/// At most `cap` bytes of a plain file.
pub(crate) fn read_capped(path: &Path, cap: u64) -> Option<Vec<u8>> {
    if !is_plain_file(path) {
        return None;
    }
    let mut bytes = Vec::new();
    File::open(path)
        .ok()?
        .take(cap)
        .read_to_end(&mut bytes)
        .ok()?;
    Some(bytes)
}

/// A session an agent may be in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Found {
    pub id: String,
    pub path: PathBuf,
    /// When the session began, when its harness says.
    pub started_unix: Option<u64>,
    pub written_unix: u64,
}

/// The session an agent that started at `started_unix` is in: the one already shown while
/// it is still a candidate, so two agents in a folder do not swap; else the one that began
/// soonest after the agent did; else, for a session resumed from long before, the one
/// written last.
pub(crate) fn pick(
    found: Vec<Found>,
    started_unix: u64,
    slack_secs: u64,
    known: Option<&str>,
) -> Option<(String, PathBuf)> {
    let earliest = started_unix.saturating_sub(slack_secs);
    let chosen = match found
        .iter()
        .position(|found| Some(found.id.as_str()) == known)
    {
        Some(index) => found.into_iter().nth(index),
        None => {
            let began_since = found
                .iter()
                .filter_map(|found| Some((found.started_unix?, found)))
                .filter(|(began, _)| *began >= earliest)
                .min_by_key(|(began, _)| *began)
                .map(|(_, found)| found.id.clone());
            match began_since {
                Some(id) => found.into_iter().find(|found| found.id == id),
                None => found.into_iter().max_by_key(|found| found.written_unix),
            }
        }
    };
    chosen.map(|found| (found.id, found.path))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(id: &str, started_unix: Option<u64>, written_unix: u64) -> Found {
        Found {
            id: id.into(),
            path: PathBuf::from(id),
            started_unix,
            written_unix,
        }
    }

    fn picked(candidates: &[Found], started: u64, known: Option<&str>) -> Option<String> {
        pick(candidates.to_vec(), started, 10, known).map(|(id, _)| id)
    }

    #[test]
    fn two_agents_in_one_folder_each_keep_their_own_session() {
        let both = [
            found("first", Some(1000), 1500),
            found("second", Some(1200), 1600),
        ];
        assert_eq!(picked(&both, 1000, None).as_deref(), Some("first"));
        assert_eq!(picked(&both, 1200, None).as_deref(), Some("second"));
    }

    #[test]
    fn the_session_shown_stays_while_it_is_a_candidate() {
        let both = [found("old", Some(10), 1500), found("new", Some(1200), 1600)];
        assert_eq!(picked(&both, 1000, Some("old")).as_deref(), Some("old"));
        assert_eq!(picked(&both, 1000, Some("gone")).as_deref(), Some("new"));
    }

    #[test]
    fn a_resumed_session_is_the_one_written_last() {
        let resumed = [found("a", Some(10), 1500), found("b", None, 1700)];
        assert_eq!(picked(&resumed, 1000, None).as_deref(), Some("b"));
    }

    #[test]
    fn empty_paths_name_no_folder() {
        assert!(!same_dir("", "/"));
        assert!(!same_dir("/", ""));
        assert!(same_dir("/tmp/", "/tmp"));
    }
}
