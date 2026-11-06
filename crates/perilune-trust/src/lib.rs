//! Trust records for directories, repositories and plugins.
//!
//! Nothing a directory or repository supplies is read or run until the user approves it
//! with `peri trust allow`: project-local config (`.perilune.toml`), full git status in the
//! prompt, and plugins a project asks for. An approval of a local config pins its contents,
//! so any later edit has to be approved again.

mod env_name;
mod local;
mod private_file;
mod record;
mod store;

use std::path::PathBuf;

pub use env_name::validate_env_name;
pub use local::{
    LOCAL_CONFIG_NAME, LocalConfig, MAX_LOCAL_CONFIG_BYTES, find_local_config, read_local_config,
};
pub use record::{Decision, RecordKind, TrustRecord};
pub use store::{TrustStatus, TrustStore};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Path(#[from] perilune_config::PathError),
    #[error("{path}: {source}")]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("{path}: {message}")]
    InvalidStore { path: PathBuf, message: String },
    #[error("{path} was written by a newer Perilune (format {version})")]
    NewerStore { path: PathBuf, version: u32 },
    #[error("could not write trust records: {0}")]
    Serialize(#[from] toml::ser::Error),
    #[error("{path}: {message}")]
    InvalidLocalConfig { path: PathBuf, message: String },
    #[error("env.{name} is not allowed in a local config: it {reason}")]
    ForbiddenEnvName { name: String, reason: &'static str },
    #[error("{path} is larger than {limit} bytes, too large to review")]
    LocalConfigTooLarge { path: PathBuf, limit: usize },
    #[error("{path} has no .perilune.toml and is not a git repository root")]
    NothingToTrust { path: PathBuf },
    #[error("{path} changed after it was reviewed; review it again")]
    ChangedSinceReview { path: PathBuf },
}

impl Error {
    fn io(path: &std::path::Path, source: std::io::Error) -> Self {
        Self::Io {
            path: path.to_path_buf(),
            source,
        }
    }
}

pub type Result<T, E = Error> = std::result::Result<T, E>;
