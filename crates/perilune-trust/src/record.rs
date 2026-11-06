use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RecordKind {
    /// A directory holding a `.perilune.toml`.
    Directory,
    /// A git repository root, whose status the prompt may read in full.
    Repository,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Decision {
    Allow,
    Deny,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TrustRecord {
    pub kind: RecordKind,
    /// Canonical, so symlinks cannot make one approval cover another directory.
    pub path: PathBuf,
    pub decision: Decision,
    /// Unix time in seconds.
    pub decided_at: u64,
    /// blake3 of the approved local config, for allowed directories.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config_hash: Option<String>,
    /// The approved local config itself, so a later edit can be shown as a diff.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config: Option<String>,
}

impl TrustRecord {
    pub(crate) fn new(kind: RecordKind, path: &Path, decision: Decision) -> Self {
        Self {
            kind,
            path: path.to_path_buf(),
            decision,
            decided_at: now(),
            config_hash: None,
            config: None,
        }
    }

    pub(crate) fn approving(path: &Path, config: String) -> Self {
        Self {
            config_hash: Some(hash(&config)),
            config: Some(config),
            ..Self::new(RecordKind::Directory, path, Decision::Allow)
        }
    }

    /// Whether `contents` is exactly what was approved.
    pub(crate) fn approves(&self, contents: &str) -> bool {
        self.decision == Decision::Allow
            && self.config_hash.as_deref() == Some(hash(contents).as_str())
    }
}

/// The trust file: a format version and the records, sorted by kind and path.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct StoreFile<R> {
    pub version: u32,
    #[serde(default)]
    pub records: R,
}

pub(crate) const STORE_VERSION: u32 = 1;

pub(crate) fn hash(contents: &str) -> String {
    blake3::hash(contents.as_bytes()).to_hex().to_string()
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs())
}
