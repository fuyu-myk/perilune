use std::collections::BTreeSet;
use std::fmt;
use std::path::{Path, PathBuf};

use perilune_safety::text::{classify, strip};
use serde::{Deserialize, Serialize};

/// What a plugin may touch beyond the values Perilune hands it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Capabilities {
    /// Directories the plugin may read, never write.
    pub read: BTreeSet<ReadPath>,
    /// Environment variables the plugin may read.
    pub env: BTreeSet<String>,
    /// Programs the plugin may run, by name, looked up on PATH.
    pub exec: BTreeSet<String>,
    /// Hosts the plugin wants to reach. Not supported, so never granted.
    pub network: BTreeSet<String>,
    /// Whether the plugin may read recent command history.
    pub history: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct InvalidCapability(String);

impl Capabilities {
    pub fn is_empty(&self) -> bool {
        self == &Self::default()
    }

    /// Everything in `self` that `other` does not have.
    pub fn difference(&self, other: &Capabilities) -> Capabilities {
        Capabilities {
            read: self.read.difference(&other.read).cloned().collect(),
            env: self.env.difference(&other.env).cloned().collect(),
            exec: self.exec.difference(&other.exec).cloned().collect(),
            network: self.network.difference(&other.network).cloned().collect(),
            history: self.history && !other.history,
        }
    }

    pub fn covers(&self, requested: &Capabilities) -> bool {
        requested.difference(self).is_empty()
    }

    pub(crate) fn validate(&self) -> Result<(), InvalidCapability> {
        if let Some(name) = self.env.iter().find(|name| !is_env_name(name)) {
            return Err(InvalidCapability(format!(
                "env: {name:?} is not an environment variable name"
            )));
        }
        if let Some(program) = self.exec.iter().find(|program| !is_program_name(program)) {
            return Err(InvalidCapability(format!(
                "exec: {program:?} must be a program name without slashes, found on PATH"
            )));
        }
        if !self.network.is_empty() {
            let hosts: Vec<String> = self.network.iter().map(|host| strip(host)).collect();
            return Err(InvalidCapability(format!(
                "network: this plugin wants to reach {}, but Perilune plugins cannot use the network yet",
                hosts.join(", ")
            )));
        }
        Ok(())
    }

    /// One line per capability, worded for someone deciding whether to allow it.
    pub fn describe(&self) -> Vec<String> {
        let mut lines: Vec<String> = self
            .read
            .iter()
            .map(|path| match path {
                ReadPath::Cwd => {
                    "read files in whatever directory you are in, including subdirectories"
                        .to_owned()
                }
                other => format!("read files in {other}, including subdirectories"),
            })
            .collect();
        if !self.env.is_empty() {
            lines.push(format!(
                "read the environment variables {}",
                join(&self.env)
            ));
        }
        lines.extend(
            self.exec
                .iter()
                .map(|program| format!("run {program} with any arguments, outside the sandbox")),
        );
        if !self.network.is_empty() {
            lines.push(format!("connect to {}", join(&self.network)));
        }
        if self.history {
            lines
                .push("read your command history, including each command as you run it".to_owned());
        }
        lines
    }
}

fn join(items: &BTreeSet<String>) -> String {
    items
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join(", ")
}

fn is_env_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|first| first.is_ascii_alphabetic() || first == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn is_program_name(name: &str) -> bool {
    !matches!(name, "" | "." | "..")
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '+' | '-'))
}

/// Capabilities an install adds to, or drops from, what was approved before.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CapabilityDiff {
    pub added: Capabilities,
    pub removed: Capabilities,
}

impl CapabilityDiff {
    pub fn between(approved: Option<&Capabilities>, requested: &Capabilities) -> Self {
        let none = Capabilities::default();
        let approved = approved.unwrap_or(&none);
        Self {
            added: requested.difference(approved),
            removed: approved.difference(requested),
        }
    }
}

/// A directory a plugin may read, as written in its manifest.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub enum ReadPath {
    /// The working directory of each call.
    Cwd,
    /// A directory under the user's home, relative to it.
    Home(PathBuf),
    Absolute(PathBuf),
}

impl ReadPath {
    /// Where this is on disk for one call, if it can be resolved.
    pub fn resolve(&self, cwd: Option<&Path>, home: Option<&Path>) -> Option<PathBuf> {
        match self {
            ReadPath::Cwd => cwd.map(Path::to_path_buf),
            ReadPath::Home(relative) => home.map(|home| home.join(relative)),
            ReadPath::Absolute(path) => Some(path.clone()),
        }
    }
}

impl TryFrom<String> for ReadPath {
    type Error = InvalidCapability;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        let invalid = |why: &str| InvalidCapability(format!("read: {text:?} {why}"));
        if text.chars().any(|c| classify(c).is_some()) {
            return Err(invalid("contains control or invisible characters"));
        }
        if text == "cwd" {
            return Ok(ReadPath::Cwd);
        }
        let (path, home) = match text.strip_prefix("~/") {
            Some(relative) => (Path::new(relative), true),
            None if text.starts_with('/') => (Path::new(&text), false),
            None => return Err(invalid("must be cwd, an absolute path or start with ~/")),
        };
        let traverses = path
            .to_str()
            .is_some_and(|text| text.split('/').any(|part| matches!(part, "." | "..")));
        if traverses {
            return Err(invalid("must not contain . or .. components"));
        }
        if home {
            if path.as_os_str().is_empty() || path.is_absolute() {
                return Err(invalid("must name a directory under your home"));
            }
            Ok(ReadPath::Home(path.to_path_buf()))
        } else {
            Ok(ReadPath::Absolute(path.to_path_buf()))
        }
    }
}

impl From<ReadPath> for String {
    fn from(path: ReadPath) -> String {
        path.to_string()
    }
}

impl fmt::Display for ReadPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ReadPath::Cwd => f.write_str("cwd"),
            ReadPath::Home(relative) => write!(f, "~/{}", relative.display()),
            ReadPath::Absolute(path) => write!(f, "{}", path.display()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(text: &str) -> Result<ReadPath, InvalidCapability> {
        ReadPath::try_from(text.to_owned())
    }

    fn caps(text: &str) -> Capabilities {
        toml::from_str(text).unwrap()
    }

    #[test]
    fn read_paths_are_cwd_absolute_or_home() {
        assert_eq!(read("cwd").unwrap(), ReadPath::Cwd);
        assert_eq!(
            read("/etc/hosts.d").unwrap(),
            ReadPath::Absolute("/etc/hosts.d".into())
        );
        assert_eq!(read("~/notes").unwrap(), ReadPath::Home("notes".into()));
        assert_eq!(read("~/notes").unwrap().to_string(), "~/notes");
        for bad in [
            "notes",
            "./notes",
            "~",
            "~/",
            "~//etc",
            "/a/../b",
            "~/a/./b",
            "/a\x1b[2J",
        ] {
            assert!(read(bad).is_err(), "{bad} should be refused");
        }
    }

    #[test]
    fn home_paths_resolve_against_home() {
        let home = Path::new("/home/u");
        let cwd = Path::new("/work");
        assert_eq!(
            read("~/notes").unwrap().resolve(Some(cwd), Some(home)),
            Some(PathBuf::from("/home/u/notes"))
        );
        assert_eq!(ReadPath::Cwd.resolve(Some(cwd), None), Some(cwd.into()));
        assert_eq!(read("~/notes").unwrap().resolve(Some(cwd), None), None);
    }

    #[test]
    fn names_are_validated() {
        assert!(
            caps("env = [\"EDITOR\", \"_X1\"]\nexec = [\"git\", \"g++\"]")
                .validate()
                .is_ok()
        );
        assert!(caps("env = [\"1X\"]").validate().is_err());
        assert!(caps("env = [\"A-B\"]").validate().is_err());
        assert!(caps("exec = [\"/bin/sh\"]").validate().is_err());
        assert!(caps("exec = [\"..\"]").validate().is_err());
        assert!(caps("exec = [\"git status\"]").validate().is_err());
    }

    #[test]
    fn network_is_refused_with_a_reason() {
        let err = caps("network = [\"example.com\"]").validate().unwrap_err();
        assert!(err.to_string().contains("cannot use the network"), "{err}");
        assert!(err.to_string().contains("example.com"), "{err}");
    }

    #[test]
    fn diff_reports_added_and_removed() {
        let old = caps("read = [\"cwd\"]\nexec = [\"git\"]");
        let new = caps("read = [\"cwd\", \"~/notes\"]\nhistory = true");
        let diff = CapabilityDiff::between(Some(&old), &new);
        assert_eq!(diff.added, caps("read = [\"~/notes\"]\nhistory = true"));
        assert_eq!(diff.removed, caps("exec = [\"git\"]"));
        assert!(old.covers(&caps("read = [\"cwd\"]")));
        assert!(!old.covers(&new));
        assert_eq!(CapabilityDiff::between(None, &new).added, new);
    }

    #[test]
    fn descriptions_name_every_capability() {
        let lines = caps(
            "read = [\"cwd\", \"/opt/data\"]\nenv = [\"TERM\"]\nexec = [\"git\"]\nhistory = true",
        )
        .describe();
        let text = lines.join("\n");
        assert_eq!(lines.len(), 5, "{text}");
        for needle in [
            "whatever directory",
            "/opt/data",
            "TERM",
            "run git",
            "history",
        ] {
            assert!(text.contains(needle), "{needle} missing from {text}");
        }
    }
}
