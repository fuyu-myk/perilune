use std::fmt;
use std::io;
use std::path::{Path, PathBuf};

use perilune_config::PathError;
use perilune_safety::text::strip;

#[derive(Debug, thiserror::Error)]
pub enum PluginError {
    #[error("{}: {message}", location(path, *line))]
    Manifest {
        path: PathBuf,
        line: Option<usize>,
        message: String,
    },
    #[error("{}: not a WebAssembly component", path.display())]
    NotAComponent { path: PathBuf },
    #[error("{}: {message}", path.display())]
    Approvals { path: PathBuf, message: String },
    #[error("{}: {source}", path.display())]
    Io { path: PathBuf, source: io::Error },
    #[error(transparent)]
    Paths(#[from] PathError),
    #[error("plugin {0} is not installed")]
    NotInstalled(String),
    #[error("plugin {0} is not loaded")]
    NotLoaded(String),
    #[error("plugin {plugin} has no segment {segment}")]
    UnknownSegment { plugin: String, segment: String },
    #[error("plugin {plugin} has no command {command}")]
    UnknownCommand { plugin: String, command: String },
    #[error("plugins need an absolute working directory, got {}", .0.display())]
    RelativeCwd(PathBuf),
    #[error("plugin {plugin} is disabled until Perilune restarts: it {reason}")]
    Disabled { plugin: String, reason: String },
    #[error("plugin {plugin} was stopped and is disabled until Perilune restarts: it {reason}")]
    Stopped { plugin: String, reason: String },
    #[error("could not prepare a sandbox for plugin {plugin}: {message}")]
    Sandbox { plugin: String, message: String },
    #[error("could not start the plugin engine: {0}")]
    Engine(String),
}

pub type Result<T> = std::result::Result<T, PluginError>;

impl PluginError {
    pub(crate) fn io(path: &Path) -> impl FnOnce(io::Error) -> Self + '_ {
        move |source| Self::Io {
            path: path.to_path_buf(),
            source,
        }
    }

    /// Parser messages can repeat raw keys from the file, so they are stripped for display.
    pub(crate) fn manifest(path: &Path, line: Option<usize>, message: &str) -> Self {
        Self::Manifest {
            path: path.to_path_buf(),
            line,
            message: strip(message.trim()),
        }
    }

    pub(crate) fn approvals(path: &Path, message: &str) -> Self {
        Self::Approvals {
            path: path.to_path_buf(),
            message: strip(message.trim()),
        }
    }
}

fn location(path: &Path, line: Option<usize>) -> String {
    match line {
        Some(line) => format!("{}:{line}", path.display()),
        None => path.display().to_string(),
    }
}

/// Something that went wrong while loading or listing plugins without stopping the rest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadWarning {
    /// The plugin concerned, or `None` for the plugin system as a whole.
    pub plugin: Option<String>,
    pub message: String,
}

impl LoadWarning {
    /// Messages often quote what a plugin's files contain, so they are stripped for display.
    pub(crate) fn new(plugin: &str, message: impl AsRef<str>) -> Self {
        Self {
            plugin: Some(plugin.to_owned()),
            message: strip(message.as_ref()),
        }
    }

    pub(crate) fn general(message: impl AsRef<str>) -> Self {
        Self {
            plugin: None,
            message: strip(message.as_ref()),
        }
    }
}

impl fmt::Display for LoadWarning {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.plugin {
            Some(plugin) => write!(f, "plugin {plugin}: {}", self.message),
            None => write!(f, "plugins: {}", self.message),
        }
    }
}
