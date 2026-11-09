//! The saved arrangement of windows, tabs and splits, reattached on launch.

use std::fs;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

use iced::widget::pane_grid::{self, Axis, Configuration, Node};
use perilune_proto::SessionId;
use serde::{Deserialize, Serialize};

use crate::pane::PaneId;
use crate::workspace::{Tab, WindowState};

const VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SavedLayout {
    pub version: u32,
    pub windows: Vec<SavedWindow>,
    /// The quick terminal, which reopens on its shortcut rather than at launch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quick: Option<SavedWindow>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SavedWindow {
    pub tabs: Vec<SavedNode>,
    pub active: usize,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub files_sidebar: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum SavedNode {
    Pane {
        session: Option<SessionId>,
        cwd: Option<String>,
    },
    Split {
        vertical: bool,
        ratio: f32,
        first: Box<SavedNode>,
        second: Box<SavedNode>,
    },
}

/// What a saved pane needs to come back: its session, or failing that its directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaneSeed {
    pub session: Option<SessionId>,
    pub cwd: Option<String>,
}

impl SavedLayout {
    pub fn load(path: &Path) -> Option<SavedLayout> {
        let text = fs::read_to_string(path).ok()?;
        serde_json::from_str::<SavedLayout>(&text)
            .ok()
            .filter(|layout| layout.version == VERSION)
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        let json = serde_json::to_vec_pretty(self).map_err(std::io::Error::other)?;
        let tmp = path.with_extension("json.tmp");
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&tmp)?;
        file.write_all(&json)?;
        fs::rename(tmp, path)
    }

    /// Every saved session, the quick terminal's too when `with_quick`.
    pub fn sessions(&self, with_quick: bool) -> impl Iterator<Item = SessionId> + '_ {
        self.windows
            .iter()
            .chain(self.quick.iter().filter(move |_| with_quick))
            .flat_map(|window| window.tabs.iter())
            .flat_map(SavedNode::sessions)
    }
}

impl SavedNode {
    fn sessions(&self) -> Vec<SessionId> {
        match self {
            SavedNode::Pane { session, .. } => session.iter().copied().collect(),
            SavedNode::Split { first, second, .. } => {
                [first.sessions(), second.sessions()].concat()
            }
        }
    }

    /// Rebuilds a tab, asking `start` for a pane per leaf.
    pub fn into_tab(self, start: &mut impl FnMut(PaneSeed) -> PaneId) -> Option<Tab> {
        Tab::from_configuration(self.into_configuration(start))
    }

    fn into_configuration(
        self,
        start: &mut impl FnMut(PaneSeed) -> PaneId,
    ) -> Configuration<PaneId> {
        match self {
            SavedNode::Pane { session, cwd } => {
                Configuration::Pane(start(PaneSeed { session, cwd }))
            }
            SavedNode::Split {
                vertical,
                ratio,
                first,
                second,
            } => Configuration::Split {
                axis: if vertical {
                    Axis::Vertical
                } else {
                    Axis::Horizontal
                },
                ratio: ratio.clamp(0.05, 0.95),
                a: Box::new(first.into_configuration(start)),
                b: Box::new(second.into_configuration(start)),
            },
        }
    }
}

pub fn capture(window: &WindowState, seed: &impl Fn(PaneId) -> PaneSeed) -> SavedWindow {
    SavedWindow {
        tabs: window
            .tabs
            .iter()
            .map(|tab| capture_node(&tab.grid, tab.grid.layout(), seed))
            .collect(),
        active: window.active,
        files_sidebar: window.files.is_some() || window.tui.holds_files(),
    }
}

fn capture_node(
    grid: &pane_grid::State<PaneId>,
    node: &Node,
    seed: &impl Fn(PaneId) -> PaneSeed,
) -> SavedNode {
    match node {
        Node::Pane(handle) => {
            let PaneSeed { session, cwd } =
                grid.get(*handle).map(|id| seed(*id)).unwrap_or(PaneSeed {
                    session: None,
                    cwd: None,
                });
            SavedNode::Pane { session, cwd }
        }
        Node::Split {
            axis, ratio, a, b, ..
        } => SavedNode::Split {
            vertical: *axis == Axis::Vertical,
            ratio: *ratio,
            first: Box::new(capture_node(grid, a, seed)),
            second: Box::new(capture_node(grid, b, seed)),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::axis_for_split_right;

    #[test]
    fn layouts_round_trip_through_json_and_back_into_tabs() {
        let mut window = WindowState::new();
        window.add_tab(1);
        window
            .active_tab_mut()
            .unwrap()
            .split(axis_for_split_right(), 2)
            .unwrap();
        window.add_tab(3);
        let session: SessionId = "abcdefgh".parse().unwrap();
        let saved = capture(&window, &|id| PaneSeed {
            session: (id == 1).then_some(session),
            cwd: Some(format!("/dir/{id}")),
        });
        let layout = SavedLayout {
            version: VERSION,
            windows: vec![saved],
            quick: None,
        };
        let dir = tempfile_dir();
        let path = dir.join("layout.json");
        layout.save(&path).unwrap();
        let loaded = SavedLayout::load(&path).unwrap();
        assert_eq!(loaded, layout);
        assert_eq!(loaded.sessions(true).collect::<Vec<_>>(), vec![session]);

        let mut seeds = Vec::new();
        let mut next = 10;
        let tab = loaded.windows[0].tabs[0].clone().into_tab(&mut |seed| {
            seeds.push(seed);
            next += 1;
            next
        });
        assert_eq!(tab.unwrap().grid.len(), 2);
        assert_eq!(seeds[0].session, Some(session));
        assert_eq!(seeds[1].cwd.as_deref(), Some("/dir/2"));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_quick_terminal_is_saved_apart_and_its_sessions_count() {
        let session: SessionId = "quickses".parse().unwrap();
        let quick = SavedWindow {
            tabs: vec![SavedNode::Pane {
                session: Some(session),
                cwd: None,
            }],
            active: 0,
            files_sidebar: false,
        };
        let layout = SavedLayout {
            version: VERSION,
            windows: Vec::new(),
            quick: Some(quick),
        };
        let json = serde_json::to_string(&layout).unwrap();
        assert_eq!(serde_json::from_str::<SavedLayout>(&json).unwrap(), layout);
        assert_eq!(layout.sessions(true).collect::<Vec<_>>(), vec![session]);
        assert_eq!(layout.sessions(false).count(), 0, "while it is off");
        let before: SavedLayout = serde_json::from_str(r#"{"version":1,"windows":[]}"#).unwrap();
        assert_eq!(before.quick, None, "layouts saved before it still load");
        let without = SavedLayout {
            quick: None,
            ..layout
        };
        let json = serde_json::to_string(&without).unwrap();
        assert!(!json.contains("quick"), "{json}");
    }

    fn tempfile_dir() -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("perilune-layout-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }
}
