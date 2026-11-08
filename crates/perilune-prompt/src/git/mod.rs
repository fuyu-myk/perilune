//! Repository state for the prompt.
//!
//! Untrusted repositories only ever get [`find_repo`] and [`read_head`], which read a few
//! small files and never run anything. [`full_status`] runs `git` and is for repositories
//! the caller has decided to trust.

mod files;
mod porcelain;
mod repo;
mod status;

use std::io;
use std::path::PathBuf;
use std::process::ExitStatus;
use std::time::Duration;

use serde::{Deserialize, Serialize};

pub use files::{FileChange, file_changes, parse_file_changes};
pub use porcelain::parse_porcelain_v2;
pub use repo::{Repo, find_repo, read_head};
pub use status::{find_git, full_status};
pub(crate) use status::{find_program, run_with_timeout};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "name", rename_all = "lowercase")]
pub enum Head {
    Branch(String),
    /// A short commit id.
    Detached(String),
    /// A branch with no commits yet.
    Unborn(String),
}

impl Head {
    /// The branch name or short commit id.
    pub fn name(&self) -> &str {
        match self {
            Head::Branch(name) | Head::Detached(name) | Head::Unborn(name) => name,
        }
    }

    /// Whether both name the same branch or commit; a branch and its unborn form match.
    pub fn same_target(&self, other: &Head) -> bool {
        let detached = |head: &Head| matches!(head, Head::Detached(_));
        detached(self) == detached(other) && self.name() == other.name()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitInfo {
    pub head: Head,
    pub staged: usize,
    pub modified: usize,
    pub untracked: usize,
    pub conflicted: usize,
    pub ahead: usize,
    pub behind: usize,
    /// False when only HEAD was read, so the counts are unknown rather than zero.
    pub complete: bool,
}

impl GitInfo {
    pub fn head_only(head: Head) -> Self {
        Self {
            head,
            staged: 0,
            modified: 0,
            untracked: 0,
            conflicted: 0,
            ahead: 0,
            behind: 0,
            complete: false,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum GitError {
    #[error("could not read {path}: {source}")]
    Read { path: PathBuf, source: io::Error },
    #[error("{path} is not a regular file")]
    NotRegularFile { path: PathBuf },
    #[error("{path} is larger than {limit} bytes")]
    TooLarge { path: PathBuf, limit: usize },
    #[error("{path} names neither a branch nor a commit")]
    InvalidHead { path: PathBuf },
    #[error("no git executable in an absolute PATH directory")]
    GitNotFound,
    #[error("could not run git: {0}")]
    Spawn(io::Error),
    #[error("lost track of the git process: {0}")]
    Wait(io::Error),
    #[error("could not read git's output: {0}")]
    Output(io::Error),
    #[error("git status took longer than {0:?} and was stopped")]
    Timeout(Duration),
    #[error("git status failed with {0}")]
    Failed(ExitStatus),
    #[error("git status printed more than {0} bytes")]
    OutputTooLarge(usize),
    #[error("unexpected git status output: {0}")]
    Malformed(String),
}
