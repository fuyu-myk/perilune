use std::path::PathBuf;

use perilune_safety::text::reveal_line;

/// A finished command as reported by the shell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewEntry {
    pub command: String,
    pub cwd: PathBuf,
    /// Unix time in milliseconds.
    pub started_at: i64,
    pub duration_ms: u64,
    /// `None` when the shell did not report one, for example after a signal.
    pub exit_code: Option<i32>,
    pub session: Option<String>,
    pub host: String,
}

/// A saved command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub id: i64,
    pub command: String,
    pub cwd: PathBuf,
    /// Unix time in milliseconds.
    pub started_at: i64,
    pub duration_ms: u64,
    pub exit_code: Option<i32>,
    pub session: Option<String>,
    pub host: String,
}

impl Entry {
    /// The command on one line with escape sequences and hidden characters made visible.
    pub fn display_command(&self) -> String {
        reveal_line(&self.command)
    }
}
