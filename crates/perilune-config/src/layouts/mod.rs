//! Named layouts: tabs and splits whose panes each start in a folder and run a command,
//! opened by name with `peri layout <name>` or from the palette.

mod parse;
mod tree;
mod write;

#[cfg(test)]
mod tests;

use std::fs;
use std::path::{Path, PathBuf};

use perilune_proto::{HostAlias, SessionName};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::{ConfigError, Paths};

pub use tree::Tree;

/// The most panes one layout may open.
pub const MAX_PANES: usize = 64;
/// How deep splits may nest inside one tab.
pub const MAX_DEPTH: usize = 8;
const MAX_NAME_CHARS: usize = 64;

#[derive(Debug, Clone, PartialEq)]
pub struct Layout {
    /// The folder panes start in. Without it, where the layout is opened.
    pub cwd: Option<String>,
    pub tabs: Vec<Node>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Node {
    Pane(PaneSpec),
    Split(Split),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Split {
    pub direction: Direction,
    pub children: Vec<Child>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Child {
    /// Percent of the split; children without one share what is left.
    pub size: Option<u8>,
    pub node: Node,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct PaneSpec {
    /// Typed into the pane's shell once its first prompt appears.
    pub command: Option<String>,
    pub cwd: Option<String>,
    /// A running session with this name is reattached rather than started again.
    pub name: Option<SessionName>,
    /// The machine the pane's session runs on, over ssh; this one without it.
    pub host: Option<HostAlias>,
    pub focus: bool,
}

/// Which way a split lays out its children.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Direction {
    /// Left to right.
    Right,
    /// Top to bottom.
    Down,
}

impl Layout {
    pub fn parse(text: &str, origin: &Path) -> Result<Layout, ConfigError> {
        parse::parse(text, origin)
    }

    /// Reads the layout called `name` from the layouts folder.
    pub fn load(paths: &Paths, name: &str) -> Result<Layout, ConfigError> {
        let path = layout_path(paths, name)?;
        match fs::read_to_string(&path) {
            Ok(text) => Layout::parse(&text, &path),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                Err(ConfigError::message(format!(
                    "no layout named {name:?} in {}",
                    paths.layouts_dir().display()
                )))
            }
            Err(err) => Err(ConfigError::io(&path, err)),
        }
    }

    pub fn json_schema() -> String {
        let schema = schemars::schema_for!(parse::RawLayout);
        serde_json::to_string_pretty(&schema).expect("schemas serialize")
    }

    /// Each tab as a tree of two-way splits, the shape its panes are laid out in.
    pub fn trees(&self) -> Vec<Tree<&PaneSpec>> {
        self.tabs.iter().map(tree::of_node).collect()
    }

    /// Whether any pane's session runs on another machine.
    pub fn reaches_hosts(&self) -> bool {
        self.trees()
            .iter()
            .any(|tree| tree.leaves().iter().any(|pane| pane.host.is_some()))
    }

    /// Where `pane` starts: its own `cwd`, relative to the layout's, which is relative to
    /// `base`, the folder the layout is opened from.
    pub fn directory(&self, pane: &PaneSpec, base: &Path, home: &Path) -> PathBuf {
        let root = match &self.cwd {
            Some(cwd) => expand(cwd, home, base),
            None => base.to_path_buf(),
        };
        match &pane.cwd {
            Some(cwd) => expand(cwd, home, &root),
            None => root,
        }
    }
}

fn expand(path: &str, home: &Path, relative_to: &Path) -> PathBuf {
    if path == "~" {
        home.to_path_buf()
    } else if let Some(rest) = path.strip_prefix("~/") {
        home.join(rest)
    } else {
        relative_to.join(path)
    }
}

/// Refuses names that could not be a file in the layouts folder.
pub fn check_name(name: &str) -> Result<(), ConfigError> {
    let valid = name.chars().count() <= MAX_NAME_CHARS
        && name
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphanumeric())
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'));
    if valid {
        Ok(())
    } else {
        Err(ConfigError::message(format!(
            "{name:?} is not a layout name; use letters, digits, '-', '_' and '.', like dev"
        )))
    }
}

/// The file the layout `name` lives in.
pub fn layout_path(paths: &Paths, name: &str) -> Result<PathBuf, ConfigError> {
    check_name(name)?;
    Ok(paths.layouts_dir().join(format!("{name}.toml")))
}

/// The layouts in the layouts folder, by name.
pub fn layout_names(paths: &Paths) -> Result<Vec<String>, ConfigError> {
    let dir = paths.layouts_dir();
    let entries = match fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(err) => return Err(ConfigError::io(&dir, err)),
    };
    let mut names: Vec<String> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "toml"))
        .filter_map(|path| path.file_stem()?.to_str().map(str::to_owned))
        .filter(|name| check_name(name).is_ok())
        .collect();
    names.sort();
    Ok(names)
}
