//! The saved arrangement of windows, tabs and splits, reattached on launch.

use std::collections::BTreeMap;

use iced::Size;
use iced::widget::pane_grid::{self, Axis, Configuration, Node};
use perilune_config::SavedGroup;
use perilune_proto::{HostAlias, OwnerToken, SessionId, SessionName, WinSize};

pub use perilune_config::{SavedLayout, SavedNode, SavedWindow};

use crate::app::App;
use crate::dividers::{MIN_PANE_SIZE, SPACING};
use crate::groups::{Group, GroupId};
use crate::pane::{Origin, PaneId};
use crate::remote_tab::remote_origin;
use crate::workspace::{Tab, WindowState};

/// What a saved pane needs to come back: its session, or failing that its directory,
/// both on its host when it has one.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PaneSeed {
    pub session: Option<SessionId>,
    pub cwd: Option<String>,
    pub host: Option<HostAlias>,
    /// The token a remote pane attaches its session with.
    pub owner: Option<OwnerToken>,
    /// A remote pane's session name there.
    pub name: Option<SessionName>,
    /// The session a viewer pane watches.
    pub watches: Option<SessionId>,
}

/// Rebuilds a tab, asking `start` for a pane per leaf.
pub fn into_tab(node: SavedNode, start: &mut impl FnMut(PaneSeed) -> PaneId) -> Option<Tab> {
    Tab::from_configuration(into_configuration(node, start))
}

/// The size each pane of `node` gets in `bounds`, in the order `into_tab` starts them.
pub fn pane_sizes(node: &SavedNode, bounds: Size) -> Vec<Size> {
    let mut count: PaneId = 0;
    let numbered = into_configuration(node.clone(), &mut |_| {
        count += 1;
        count - 1
    });
    let grid = pane_grid::State::with_configuration(numbered);
    let regions = grid.layout().pane_regions(SPACING, MIN_PANE_SIZE, bounds);
    let mut sizes: Vec<(PaneId, Size)> = grid
        .iter()
        .filter_map(|(pane, index)| Some((*index, regions.get(pane)?.size())))
        .collect();
    sizes.sort_by_key(|(index, _)| *index);
    sizes.into_iter().map(|(_, size)| size).collect()
}

fn into_configuration(
    node: SavedNode,
    start: &mut impl FnMut(PaneSeed) -> PaneId,
) -> Configuration<PaneId> {
    match node {
        SavedNode::Pane {
            session,
            cwd,
            host,
            owner,
            name,
            watches,
        } => Configuration::Pane(start(PaneSeed {
            session,
            cwd,
            host,
            owner,
            name,
            watches,
        })),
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

impl App {
    /// A restored pane at `size`: its session while that still runs, or a new one.
    pub(crate) fn pane_from_seed(
        &mut self,
        seed: PaneSeed,
        attachable: &[SessionId],
        size: WinSize,
    ) -> PaneId {
        let origin = if let Some(host) = seed.host.clone() {
            // A remote pane's host says whether its session still runs.
            let (config, palette) = (&self.config, &self.theme.palette);
            Origin::Remote(Box::new(remote_origin(config, palette, host, size, seed)))
        } else if let Some(watched) = seed.watches.filter(|id| attachable.contains(id)) {
            Origin::Watch(watched)
        } else if let Some(session) = seed.session.filter(|id| attachable.contains(id)) {
            Origin::Attach(session)
        } else {
            let mut options = self.spawn_options(seed.cwd);
            options.size = size;
            Origin::New(Box::new(options))
        };
        self.start_pane_at(origin, size)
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
        tab_names: window
            .tabs
            .iter()
            .enumerate()
            .filter_map(|(index, tab)| Some((index, tab.name.clone()?)))
            .collect(),
        groups: capture_groups(window),
    }
}

/// The window's groups, in the order they show.
fn capture_groups(window: &WindowState) -> Vec<SavedGroup> {
    let mut order: Vec<GroupId> = Vec::new();
    for id in window.tabs.iter().filter_map(|tab| tab.group) {
        if !order.contains(&id) {
            order.push(id);
        }
    }
    order
        .into_iter()
        .filter_map(|id| {
            let group = window.group(id)?;
            Some(SavedGroup {
                name: group.label().unwrap_or_default().to_owned(),
                color: group.color,
                collapsed: group.collapsed,
                tabs: (0..window.tabs.len())
                    .filter(|index| window.tabs[*index].group == Some(id))
                    .collect(),
            })
        })
        .collect()
}

/// Where the tab saved in front at `active` is among the tabs that came back, given the
/// saved place of each in `kept`: the next one that did, or the last, if it did not.
pub fn restored_active(kept: &[usize], active: usize) -> usize {
    kept.iter()
        .position(|index| *index >= active)
        .unwrap_or(kept.len().saturating_sub(1))
}

/// Gives restored tabs their names and groups back. `kept` holds the saved place of each
/// tab that came back, since a tab that could not be rebuilt is left out.
pub fn restore_groups(
    window: &mut WindowState,
    kept: &[usize],
    names: &BTreeMap<usize, String>,
    groups: &[SavedGroup],
) {
    let count = window.tabs.len();
    let restored = || kept.iter().enumerate().take(count);
    for (at, saved) in restored() {
        if let Some(name) = names.get(saved) {
            window.tabs[at].rename(name);
        }
    }
    for saved in groups {
        let group = Group::new(&saved.name, saved.color, saved.collapsed);
        for (at, _) in restored().filter(|(_, index)| saved.tabs.contains(index)) {
            window.tabs[at].group = Some(group.id);
        }
        window.groups.push(group);
    }
    // Also forgets groups none of whose tabs came back.
    window.normalize_groups();
}

/// `node` without the viewer panes whose sessions are not in `live`, closing the splits
/// around them; `None` when nothing is left.
pub fn without_lost_viewers(node: SavedNode, live: &[SessionId]) -> Option<SavedNode> {
    match node {
        SavedNode::Pane {
            watches: Some(id), ..
        } if !live.contains(&id) => None,
        SavedNode::Split {
            vertical,
            ratio,
            first,
            second,
        } => match (
            without_lost_viewers(*first, live),
            without_lost_viewers(*second, live),
        ) {
            (Some(first), Some(second)) => Some(SavedNode::Split {
                vertical,
                ratio,
                first: Box::new(first),
                second: Box::new(second),
            }),
            (only, None) | (None, only) => only,
        },
        pane => Some(pane),
    }
}

fn capture_node(
    grid: &pane_grid::State<PaneId>,
    node: &Node,
    seed: &impl Fn(PaneId) -> PaneSeed,
) -> SavedNode {
    match node {
        Node::Pane(handle) => {
            let PaneSeed {
                session,
                cwd,
                host,
                owner,
                name,
                watches,
            } = grid.get(*handle).map(|id| seed(*id)).unwrap_or_default();
            SavedNode::Pane {
                session,
                cwd,
                host,
                owner,
                name,
                watches,
            }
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

    use perilune_config::{GroupColor, SavedGroup};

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
        let devbox: HostAlias = "devbox".parse().unwrap();
        let saved = capture(&window, &|id| PaneSeed {
            session: (id == 1 || id == 2).then_some(session),
            cwd: Some(format!("/dir/{id}")),
            host: (id == 2).then(|| devbox.clone()),
            owner: None,
            name: None,
            watches: None,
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
        assert_eq!(seeds[0].host, None);
        assert_eq!(seeds[1].cwd.as_deref(), Some("/dir/2"));
        assert_eq!(
            (seeds[1].session, seeds[1].host.as_ref()),
            (Some(session), Some(&devbox)),
            "a remote pane comes back to its session on its host"
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_quick_terminal_is_saved_apart_and_its_sessions_count() {
        let session: SessionId = "quickses".parse().unwrap();
        let quick = SavedWindow {
            tabs: vec![SavedNode::Pane {
                session: Some(session),
                cwd: None,
                host: None,
                owner: None,
                name: None,
                watches: None,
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

    fn four_tabs() -> WindowState {
        let mut window = WindowState::new();
        window.tabs = (1..=4).map(Tab::new).collect();
        window
    }

    fn no_seed(_: PaneId) -> PaneSeed {
        PaneSeed {
            session: None,
            cwd: None,
            host: None,
            owner: None,
            name: None,
            watches: None,
        }
    }

    /// Rebuilds the saved tabs, all but those at `lost`, and what they were called.
    fn restored(saved: &SavedWindow, lost: &[usize]) -> WindowState {
        let mut window = WindowState::new();
        let mut kept = Vec::new();
        let mut next = 10;
        for (index, node) in saved.tabs.iter().cloned().enumerate() {
            if lost.contains(&index) {
                continue;
            }
            let tab = into_tab(node, &mut |_| {
                next += 1;
                next
            });
            window.tabs.push(tab.unwrap());
            kept.push(index);
        }
        window.active = restored_active(&kept, saved.active);
        restore_groups(&mut window, &kept, &saved.tab_names, &saved.groups);
        window
    }

    #[test]
    fn tab_names_and_groups_are_saved_and_come_back() {
        let mut window = four_tabs();
        window.tabs[0].rename("editor");
        let group = window.new_group(1).unwrap();
        window.add_to_group(2, group);
        window.rename_group(group, " Reading ");
        window.recolor_group(group, GroupColor::Cyan);
        window.select(3);
        window.toggle_collapsed(group);
        let saved = capture(&window, &no_seed);
        assert_eq!(saved.tab_names, [(0, "editor".to_owned())].into());
        assert_eq!(
            saved.groups,
            [SavedGroup {
                name: "Reading".into(),
                color: GroupColor::Cyan,
                collapsed: true,
                tabs: vec![1, 2],
            }]
        );

        let back = restored(&saved, &[]);
        assert_eq!(back.tabs[0].name.as_deref(), Some("editor"));
        assert_eq!(back.tabs[1].name, None);
        let id = back.tabs[1].group.unwrap();
        assert_eq!(back.tabs[2].group, Some(id));
        assert_eq!(back.tabs[3].group, None);
        let group = back.group(id).unwrap();
        assert_eq!(group.label(), Some("Reading"));
        assert_eq!(group.color, GroupColor::Cyan);
        assert!(group.collapsed);
        assert_eq!(back.active, 3);
    }

    #[test]
    fn a_tab_that_does_not_come_back_leaves_the_others_names_and_groups() {
        let mut window = four_tabs();
        window.tabs[3].rename("logs");
        let group = window.new_group(0).unwrap();
        window.add_to_group(1, group);
        let lone = window.new_group(2).unwrap();
        let saved = capture(&window, &no_seed);
        let back = restored(&saved, &[1, 2]);
        assert_eq!(back.tabs.len(), 2);
        assert_eq!(back.tabs[1].name.as_deref(), Some("logs"));
        assert!(back.tabs[0].group.is_some());
        assert_eq!(back.groups.len(), 1, "the group of the lost tab is gone");
        assert!(back.group(lone).is_none());
    }

    #[test]
    fn a_saved_group_folded_over_the_tab_in_front_keeps_it_in_front() {
        let saved = SavedWindow {
            tabs: vec![
                SavedNode::Pane {
                    session: None,
                    cwd: None,
                    host: None,
                    owner: None,
                    name: None,
                    watches: None,
                };
                2
            ],
            active: 0,
            groups: vec![SavedGroup {
                name: String::new(),
                color: GroupColor::Red,
                collapsed: true,
                tabs: vec![0, 9],
            }],
            ..SavedWindow::default()
        };
        let back = restored(&saved, &[]);
        let id = back.tabs[0].group.unwrap();
        assert_eq!(back.active, 0);
        assert!(!back.shown(back.active));
        assert!(back.group(id).unwrap().collapsed);
    }

    #[test]
    fn the_tab_in_front_comes_back_in_front_when_tabs_before_it_do_not() {
        assert_eq!(restored_active(&[0, 1, 2], 2), 2);
        assert_eq!(restored_active(&[0, 2, 3], 2), 1);
        assert_eq!(
            restored_active(&[0, 3], 2),
            1,
            "lost: the next that came back"
        );
        assert_eq!(restored_active(&[0, 1], 5), 1, "lost at the end: the last");
        assert_eq!(restored_active(&[], 3), 0);
    }

    #[test]
    fn viewer_panes_come_back_as_viewers_while_their_sessions_run() {
        let mut window = WindowState::new();
        window.add_tab(1);
        window
            .active_tab_mut()
            .unwrap()
            .split(axis_for_split_right(), 2)
            .unwrap();
        let watched: SessionId = "watchedx".parse().unwrap();
        let saved = capture(&window, &|id| PaneSeed {
            session: (id == 1).then_some(watched),
            watches: (id == 2).then_some(watched),
            ..PaneSeed::default()
        });
        let node = saved.tabs[0].clone();
        let mut seeds = Vec::new();
        let kept = without_lost_viewers(node.clone(), &[watched]).unwrap();
        into_tab(kept, &mut |seed| {
            seeds.push(seed);
            seeds.len() as PaneId
        });
        assert_eq!(
            seeds.iter().map(|seed| seed.watches).collect::<Vec<_>>(),
            [None, Some(watched)]
        );
        let gone = without_lost_viewers(node, &[]).unwrap();
        assert!(
            matches!(gone, SavedNode::Pane { watches: None, .. }),
            "the split closes around the viewer of a session that ended"
        );
    }

    fn tempfile_dir() -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("perilune-layout-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }
}
