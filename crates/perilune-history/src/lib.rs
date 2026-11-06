//! Command history store with secret filtering.
//!
//! Every finished command is offered to [`HistoryStore::record`], which saves it unless
//! [`should_save`] finds a reason not to: history is off, the command starts with a space,
//! matches an ignore pattern, or appears to contain a secret.

mod entry;
mod filter;
pub mod secrets;
mod store;

use std::path::PathBuf;

pub use entry::{Entry, NewEntry};
pub use filter::{RecordOutcome, SkipReason, should_save};
pub use secrets::SecretKind;
pub use store::HistoryStore;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Path(#[from] perilune_config::PathError),
    #[error("{path}: {source}")]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("history database: {0}")]
    Database(#[from] rusqlite::Error),
    #[error(
        "{path} uses history schema {found}, but this Perilune only understands up to {supported}"
    )]
    NewerSchema {
        path: PathBuf,
        found: i64,
        supported: i64,
    },
}

pub type Result<T, E = Error> = std::result::Result<T, E>;
