//! The saved arrangement of windows, tabs and splits, reattached on launch.

use iced::widget::pane_grid::{self, Axis, Configuration, Node};
use perilune_proto::SessionId;

pub use perilune_config::{SavedLayout, SavedNode, SavedWindow};

use crate::pane::PaneId;
use crate::workspace::{Tab, WindowState};

/// What a saved pane needs to come back: its session, or failing that its directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaneSeed {
    pub session: Option<SessionId>,
    pub cwd: Option<String>,
}

/// Rebuilds a tab, asking `start` for a pane per leaf.
pub fn into_tab(node: SavedNode, start: &mut impl FnMut(PaneSeed) -> PaneId) -> Option<Tab> {
    Tab::from_configuration(into_configuration(node, start))
}

fn into_configuration(
    node: SavedNode,
    start: &mut impl FnMut(PaneSeed) -> PaneId,
) -> Configuration<PaneId> {
    match node {
        SavedNode::Pane { session, cwd } => Configuration::Pane(start(PaneSeed { session, cwd })),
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
            a: Box::new(into_configuration(*first, start)),
            b: Box::new(into_configuration(*second, start)),
        },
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
        ..SavedWindow::default()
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
    use std::fs;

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
            version: SavedLayout::VERSION,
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
        let tab = into_tab(loaded.windows[0].tabs[0].clone(), &mut |seed| {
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
            ..SavedWindow::default()
        };
        let layout = SavedLayout {
            version: SavedLayout::VERSION,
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
