//! Reading a layout file and checking it, with errors that say which pane is wrong.

use std::fmt;
use std::path::Path;

use perilune_proto::{HostAlias, SessionName};
use schemars::JsonSchema;
use serde::Deserialize;

use super::{Child, Direction, Layout, MAX_DEPTH, MAX_PANES, Node, PaneSpec, Split};
use crate::ConfigError;

/// A named layout: tabs of panes and splits.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct RawLayout {
    /// The folder panes start in: absolute, or starting with ~. Without it, the folder the
    /// layout is opened from.
    pub cwd: Option<String>,
    /// The tabs, in order. Each is a pane or a split.
    #[serde(default)]
    pub tab: Vec<RawNode>,
}

/// A pane, or a split of panes when it has `split` and `panes`.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct RawNode {
    /// Lays `panes` out left to right or top to bottom.
    pub split: Option<Direction>,
    /// The children of a split, each a pane or another split.
    pub panes: Option<Vec<RawNode>>,
    /// Typed into the pane's shell once its first prompt appears.
    pub command: Option<String>,
    /// The folder the pane starts in. A relative path starts from the layout's `cwd`.
    /// On a `host`, it is absolute or starts with ~, and the home folder there without it.
    pub cwd: Option<String>,
    /// Runs the pane's session on this machine over ssh, named as `ssh` takes it, like
    /// "devbox" or "me@devbox".
    pub host: Option<String>,
    /// The session's name. Reopening the layout reattaches a running session of this name
    /// instead of starting the pane again.
    pub name: Option<String>,
    /// Share of the enclosing split, like "30%". Children without one share the rest.
    pub size: Option<String>,
    /// This pane has the keyboard when its tab opens.
    pub focus: Option<bool>,
}

pub(super) fn parse(text: &str, origin: &Path) -> Result<Layout, ConfigError> {
    let raw: RawLayout = crate::parse_toml(text, origin)?;
    let mut check = Check {
        origin,
        panes: 0,
        names: Vec::new(),
    };
    if let Some(cwd) = &raw.cwd
        && !(cwd.starts_with('/') || cwd == "~" || cwd.starts_with("~/"))
    {
        return Err(check.error(format!(
            "`cwd` must be absolute or start with ~, not {cwd:?}"
        )));
    }
    if raw.tab.is_empty() {
        return Err(check.error("a layout needs at least one [[tab]]".into()));
    }
    let tabs = raw
        .tab
        .into_iter()
        .enumerate()
        .map(|(index, raw)| check.tab(raw, Location::tab(index)))
        .collect::<Result<_, _>>()?;
    Ok(Layout { cwd: raw.cwd, tabs })
}

/// Where a pane is: its tab and its position in each split above it, counted from 1.
#[derive(Debug, Clone)]
struct Location {
    tab: usize,
    path: Vec<usize>,
}

impl Location {
    fn tab(index: usize) -> Self {
        Self {
            tab: index + 1,
            path: Vec::new(),
        }
    }

    fn child(&self, index: usize) -> Self {
        let mut path = self.path.clone();
        path.push(index + 1);
        Self {
            tab: self.tab,
            path,
        }
    }
}

impl fmt::Display for Location {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "tab {}", self.tab)?;
        if !self.path.is_empty() {
            let path: Vec<String> = self.path.iter().map(ToString::to_string).collect();
            write!(f, ", pane {}", path.join("."))?;
        }
        Ok(())
    }
}

struct Check<'a> {
    origin: &'a Path,
    panes: usize,
    /// The session names given so far, each on its host.
    names: Vec<(Option<HostAlias>, SessionName, Location)>,
}

impl Check<'_> {
    fn error(&self, message: String) -> ConfigError {
        ConfigError {
            origin: Some(self.origin.to_path_buf()),
            line: None,
            message,
        }
    }

    fn at(&self, at: &Location, message: impl fmt::Display) -> ConfigError {
        self.error(format!("{at}: {message}"))
    }

    fn tab(&mut self, raw: RawNode, at: Location) -> Result<Node, ConfigError> {
        if raw.size.is_some() {
            return Err(self.at(&at, "`size` only applies to the panes of a split"));
        }
        let node = self.node(raw, &at, 0)?;
        if focused(&node) > 1 {
            return Err(self.at(&at, "only one pane can have `focus = true`"));
        }
        Ok(node)
    }

    fn node(&mut self, mut raw: RawNode, at: &Location, depth: usize) -> Result<Node, ConfigError> {
        match (raw.split, raw.panes.take()) {
            (Some(direction), Some(panes)) => {
                let misplaced = [
                    ("command", raw.command.is_some()),
                    ("cwd", raw.cwd.is_some()),
                    ("name", raw.name.is_some()),
                    ("host", raw.host.is_some()),
                    ("focus", raw.focus.is_some()),
                ];
                if let Some((key, _)) = misplaced.iter().find(|(_, present)| *present) {
                    return Err(self.at(
                        at,
                        format!("a split can't have `{key}`; put it on one of its panes"),
                    ));
                }
                self.split(direction, panes, at, depth)
            }
            (None, Some(_)) => Err(self.at(
                at,
                "`panes` needs `split = \"right\"` or `split = \"down\"`",
            )),
            (Some(_), None) => Err(self.at(at, "`split` needs a `panes` list")),
            (None, None) => self.pane(raw, at),
        }
    }

    fn split(
        &mut self,
        direction: Direction,
        panes: Vec<RawNode>,
        at: &Location,
        depth: usize,
    ) -> Result<Node, ConfigError> {
        if depth >= MAX_DEPTH {
            return Err(self.at(at, format!("splits nest at most {MAX_DEPTH} deep")));
        }
        if panes.len() < 2 {
            return Err(self.at(at, "a split needs at least two panes"));
        }
        let mut children = Vec::with_capacity(panes.len());
        for (index, mut raw) in panes.into_iter().enumerate() {
            let at = at.child(index);
            let size = match raw.size.take() {
                Some(text) => Some(percent(&text).ok_or_else(|| {
                    self.at(
                        &at,
                        "`size` must be a percentage from 1% to 99%, like \"30%\"",
                    )
                })?),
                None => None,
            };
            let node = self.node(raw, &at, depth + 1)?;
            children.push(Child { size, node });
        }
        self.check_sizes(&children, at)?;
        Ok(Node::Split(Split {
            direction,
            children,
        }))
    }

    fn check_sizes(&self, children: &[Child], at: &Location) -> Result<(), ConfigError> {
        let total: u32 = children.iter().filter_map(|c| c.size).map(u32::from).sum();
        let free = children.iter().filter(|c| c.size.is_none()).count();
        if free == 0 && total != 100 {
            return Err(self.at(
                at,
                format!("every pane has a `size`, so they must add up to 100%, not {total}%"),
            ));
        }
        if free > 0 && total >= 100 {
            return Err(self.at(
                at,
                format!("the sizes add up to {total}%, leaving no room for the panes without one"),
            ));
        }
        Ok(())
    }

    fn pane(&mut self, raw: RawNode, at: &Location) -> Result<Node, ConfigError> {
        let RawNode {
            command,
            cwd,
            name,
            host,
            focus,
            ..
        } = raw;
        self.panes += 1;
        if self.panes > MAX_PANES {
            return Err(self.error(format!("a layout opens at most {MAX_PANES} panes")));
        }
        let command = command.map(|command| command.trim().to_owned());
        if let Some(command) = &command {
            if command.is_empty() {
                return Err(self.at(at, "`command` is empty"));
            }
            if command.chars().any(char::is_control) {
                return Err(self.at(at, "`command` must be one line; join commands with && or ;"));
            }
        }
        if cwd.as_deref().is_some_and(|cwd| cwd.trim().is_empty()) {
            return Err(self.at(at, "`cwd` is empty"));
        }
        let host = match host {
            Some(host) => Some(
                host.parse::<HostAlias>()
                    .map_err(|err| self.at(at, format!("`host`: {err}")))?,
            ),
            None => None,
        };
        // Folders there start from its home, as this machine's layout folder is not there.
        if let (Some(_), Some(cwd)) = (&host, &cwd)
            && !(cwd.starts_with('/') || cwd == "~" || cwd.starts_with("~/"))
        {
            return Err(self.at(
                at,
                format!("on a `host`, `cwd` must be absolute or start with ~, not {cwd:?}"),
            ));
        }
        let name = match name {
            Some(name) => Some(self.name(&name, host.as_ref(), at)?),
            None => None,
        };
        Ok(Node::Pane(PaneSpec {
            command,
            cwd,
            name,
            host,
            focus: focus.unwrap_or(false),
        }))
    }

    /// Names must differ among the sessions of one machine.
    fn name(
        &mut self,
        text: &str,
        host: Option<&HostAlias>,
        at: &Location,
    ) -> Result<SessionName, ConfigError> {
        let name: SessionName = text
            .parse()
            .map_err(|err| self.at(at, format!("`name`: {err}")))?;
        let taken = self
            .names
            .iter()
            .find(|(on, taken, _)| on.as_ref() == host && *taken == name);
        if let Some((_, _, first)) = taken {
            return Err(self.at(
                at,
                format!("the name {:?} is already used by {first}", name.as_str()),
            ));
        }
        self.names.push((host.cloned(), name.clone(), at.clone()));
        Ok(name)
    }
}

/// "30%" as 30, for whole percentages from 1 to 99.
fn percent(text: &str) -> Option<u8> {
    let number: u8 = text.trim().strip_suffix('%')?.trim_end().parse().ok()?;
    (1..=99).contains(&number).then_some(number)
}

fn focused(node: &Node) -> usize {
    match node {
        Node::Pane(pane) => usize::from(pane.focus),
        Node::Split(split) => split.children.iter().map(|c| focused(&c.node)).sum(),
    }
}
