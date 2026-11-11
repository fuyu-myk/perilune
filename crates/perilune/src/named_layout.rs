//! Named layouts in a window: opened from the palette, or the tabs `peri layout` laid out
//! from sessions it found or started.

use std::collections::HashSet;
use std::path::PathBuf;
use std::time::Instant;

use iced::widget::pane_grid::{Axis, Configuration};
use iced::{Task, window};
use perilune_client::layout::{Planned, RemoteStart, Start, TabPlan, plan};
use perilune_client::live_sessions;
use perilune_config::layouts::{Direction, Layout, MAX_PANES, Tree};
use perilune_proto::SessionId;
use perilune_term::TabTree;

use crate::app::{App, Message};
use crate::pane::PaneId;
use crate::workspace::Tab;

impl App {
    /// Opens the layout `name` in `window`, relative to the folder of its focused pane.
    pub fn open_named_layout(&mut self, window: window::Id, name: &str) -> Task<Message> {
        let focused = self
            .windows
            .get(&window)
            .and_then(|state| state.focused_pane());
        self.open_layout_in(window, name, focused)
    }

    /// Opens the layout `name` that `peri layout` asked for in `from`, relative to its
    /// folder: only from a pane on this machine that has the keyboard, and a few a minute.
    pub fn open_layout_from(&mut self, from: PaneId, name: &str) -> Task<Message> {
        if self.panes.get(&from).is_none_or(|pane| pane.is_remote()) {
            return Task::none();
        }
        let Some(window) = self.typed_at(from) else {
            return Task::none();
        };
        if !self.remote.may_open_layout(Instant::now()) {
            self.notice = Some(format!("Not opening {name}: layouts were opened just now").into());
            return Task::none();
        }
        self.open_layout_in(window, name, Some(from))
    }

    fn open_layout_in(
        &mut self,
        window: window::Id,
        name: &str,
        from: Option<PaneId>,
    ) -> Task<Message> {
        match self.plan_layout(name, from) {
            Ok(tabs) => self.add_layout_tabs(window, tabs),
            Err(err) => {
                self.notice = Some(format!("Could not open {name}: {err}").into());
                Task::none()
            }
        }
    }

    /// The tabs of the layout `name`, its folders relative to `from`'s.
    fn plan_layout(&self, name: &str, from: Option<PaneId>) -> Result<Vec<TabPlan>, String> {
        let layout = Layout::load(&self.paths, name).map_err(|err| err.to_string())?;
        let live = live_sessions(&self.paths).map_err(|err| err.to_string())?;
        let home = std::env::var_os("HOME").map_or_else(|| PathBuf::from("/"), PathBuf::from);
        let base = from
            .and_then(|pane| self.panes.get(&pane))
            .filter(|pane| pane.remote.is_none() && !pane.is_remote())
            .and_then(|pane| pane.cwd.clone())
            .map_or_else(|| home.clone(), PathBuf::from);
        plan(&layout, &live, &base, &home).map_err(|err| err.to_string())
    }

    /// Shows the tabs `peri layout` sent from `from`. Tabs naming a session that is not
    /// running are left out, so stray output cannot open dead tabs.
    pub fn open_sent_layout(&mut self, from: PaneId, tabs: Vec<TabTree>) -> Task<Message> {
        let Some(window) = self.floating_window(from).or_else(|| {
            crate::workspace::find_window(self.windows.iter(), from).map(|(window, _)| window)
        }) else {
            return Task::none();
        };
        let tabs = sent_tabs(tabs, |id| self.paths.socket_path(id.as_str()).exists());
        self.add_layout_tabs(window, tabs)
    }

    /// Adds a tab per tree after the active one, and selects the tab with the focused
    /// pane, or else the first. A tab whose session is already on screen is not opened
    /// again, since attaching would take it from its pane; that pane comes forward instead.
    fn add_layout_tabs(&mut self, window: window::Id, tabs: Vec<TabPlan>) -> Task<Message> {
        if !self.windows.contains_key(&window) {
            return Task::none();
        }
        let mut first = None;
        let mut focused = None;
        let mut shown = None;
        for tab in tabs {
            let tree = match tab {
                TabPlan::Attached(session) => {
                    shown.get_or_insert(Shown::Session(session));
                    continue;
                }
                TabPlan::Open(tree) => tree,
            };
            if let Some(pane) = self.first_shown(&tree) {
                shown.get_or_insert(pane);
                continue;
            }
            let mut focus = None;
            let built = configuration(tree, &mut |planned: Planned| {
                let pane = self.start_planned(window, planned.start);
                if planned.focus {
                    focus = Some(pane);
                }
                pane
            });
            let Some(mut tab) = Tab::from_configuration(built) else {
                continue;
            };
            if let Some(handle) = focus.and_then(|pane| tab.handle_of(pane)) {
                tab.focus = handle;
            }
            let Some(state) = self.windows.get_mut(&window) else {
                return Task::none();
            };
            let index = state.insert_tab(tab);
            first.get_or_insert(index);
            if focus.is_some() {
                focused.get_or_insert(index);
            }
        }
        if let Some(index) = focused.or(first) {
            if let Some(state) = self.windows.get_mut(&window) {
                state.select(index);
            }
            self.save_layout();
            return window::gain_focus(window);
        }
        match shown {
            Some(Shown::Session(session)) => self.open_session_in(window, session),
            Some(Shown::Pane(pane)) => {
                self.bring_forward(pane);
                Task::none()
            }
            None => Task::none(),
        }
    }

    /// A session of the tab already on screen, which opening the tab would take from its
    /// pane: one here by id, or one on another machine by its name there.
    fn first_shown(&self, tree: &Tree<Planned>) -> Option<Shown> {
        tree.leaves()
            .iter()
            .find_map(|planned| match &planned.start {
                Start::Attach(id) => self
                    .panes
                    .values()
                    .any(|pane| pane.shows(None, *id))
                    .then_some(Shown::Session(*id)),
                Start::Remote(RemoteStart {
                    host,
                    name: Some(name),
                    ..
                }) => self
                    .panes
                    .values()
                    .find(|pane| {
                        let shown = pane.info.as_ref().and_then(|info| info.name.as_ref());
                        let asked = pane
                            .machine
                            .as_ref()
                            .and_then(|machine| machine.asked.as_ref());
                        pane.host() == Some(host) && (shown == Some(name) || asked == Some(name))
                    })
                    .map(|pane| Shown::Pane(pane.id)),
                Start::Spawn(_) | Start::Remote(_) => None,
            })
    }

    fn start_planned(&mut self, window: window::Id, start: Start) -> PaneId {
        match start {
            Start::Attach(session) => self.attach_pane(window, session),
            Start::Spawn(spec) => {
                let mut options = self.spawn_options(None);
                spec.apply(&mut options);
                self.spawn_pane(window, options)
            }
            Start::Remote(remote) => self.layout_remote_pane(window, remote),
        }
    }
}

/// What a layout's tab already on screen shows, to bring forward instead of opening.
enum Shown {
    Session(SessionId),
    Pane(PaneId),
}

/// The tabs `peri layout` sent that can be shown: every session in them is `running`
/// and named nowhere else in the request, and together they hold a layout's panes at most.
fn sent_tabs(tabs: Vec<TabTree>, running: impl Fn(SessionId) -> bool) -> Vec<TabPlan> {
    let mut seen = HashSet::new();
    let mut shown = Vec::new();
    for tree in tabs.into_iter().filter_map(from_tab_tree) {
        let ids: Vec<SessionId> = tree
            .leaves()
            .iter()
            .filter_map(|planned| match planned.start {
                Start::Attach(id) => Some(id),
                Start::Spawn(_) | Start::Remote(_) => None,
            })
            .collect();
        let fresh = ids.iter().all(|id| running(*id) && !seen.contains(id))
            && ids.iter().collect::<HashSet<_>>().len() == ids.len();
        if !fresh || seen.len() + ids.len() > MAX_PANES {
            continue;
        }
        seen.extend(ids);
        shown.push(TabPlan::Open(tree));
    }
    shown
}

/// The panes of a tab `peri layout` sent, each attaching its session.
fn from_tab_tree(tree: TabTree) -> Option<Tree<Planned>> {
    Some(match tree {
        TabTree::Session { id, focus } => Tree::Pane(Planned {
            start: Start::Attach(id.parse().ok()?),
            focus,
        }),
        TabTree::Split {
            down,
            permille,
            first,
            second,
        } => Tree::Split {
            direction: if down {
                Direction::Down
            } else {
                Direction::Right
            },
            ratio: f32::from(permille) / 1000.0,
            first: Box::new(from_tab_tree(*first)?),
            second: Box::new(from_tab_tree(*second)?),
        },
    })
}

/// The split layout of `tree`, asking `start` for each pane.
fn configuration<T>(tree: Tree<T>, start: &mut impl FnMut(T) -> PaneId) -> Configuration<PaneId> {
    match tree {
        Tree::Pane(value) => Configuration::Pane(start(value)),
        Tree::Split {
            direction,
            ratio,
            first,
            second,
        } => Configuration::Split {
            axis: match direction {
                Direction::Right => Axis::Vertical,
                Direction::Down => Axis::Horizontal,
            },
            ratio: ratio.clamp(0.05, 0.95),
            a: Box::new(configuration(*first, start)),
            b: Box::new(configuration(*second, start)),
        },
    }
}

#[cfg(test)]
mod tests {
    use iced::widget::pane_grid::Node;

    use super::*;

    #[test]
    fn a_sent_tab_becomes_splits_of_attached_sessions() {
        let sent = TabTree::parse("R600(abcdefgh,D250(*ijklmnop,rstuvwx2))").unwrap();
        let tree = from_tab_tree(sent).unwrap();
        let leaves: Vec<_> = tree.leaves().into_iter().cloned().collect();
        let attach = |id: &str, focus| Planned {
            start: Start::Attach(id.parse().unwrap()),
            focus,
        };
        assert_eq!(
            leaves,
            [
                attach("abcdefgh", false),
                attach("ijklmnop", true),
                attach("rstuvwx2", false)
            ]
        );
    }

    fn ids(tab: &TabPlan) -> Vec<String> {
        let TabPlan::Open(tree) = tab else {
            panic!("sent tabs are opened");
        };
        tree.leaves()
            .iter()
            .map(|planned| match &planned.start {
                Start::Attach(id) => id.to_string(),
                Start::Spawn(_) | Start::Remote(_) => panic!("sent tabs only attach"),
            })
            .collect()
    }

    #[test]
    fn sent_tabs_show_each_running_session_once_and_no_more_than_a_layout_holds() {
        let tab = |text: &str| TabTree::parse(text).unwrap();
        let tabs = sent_tabs(
            vec![
                tab("R500(abcdefgh,ijklmnop)"),
                tab("abcdefgh"),
                tab("D500(qrstuvwx,qrstuvwx)"),
                tab("zzzzzzzz"),
                tab("rstuvwx2"),
            ],
            |id| id.as_str() != "zzzzzzzz",
        );
        let shown: Vec<Vec<String>> = tabs.iter().map(ids).collect();
        assert_eq!(shown, [vec!["abcdefgh", "ijklmnop"], vec!["rstuvwx2"]]);

        let many = (0..MAX_PANES + 5)
            .map(|_| TabTree::Session {
                id: SessionId::random().to_string(),
                focus: false,
            })
            .collect();
        assert_eq!(sent_tabs(many, |_| true).len(), MAX_PANES);
    }

    #[test]
    fn layout_trees_build_the_pane_grid_with_their_shares() {
        let tree = Tree::Split {
            direction: Direction::Right,
            ratio: 0.6,
            first: Box::new(Tree::Pane("editor")),
            second: Box::new(Tree::Split {
                direction: Direction::Down,
                ratio: 0.25,
                first: Box::new(Tree::Pane("server")),
                second: Box::new(Tree::Pane("tests")),
            }),
        };
        let mut started = Vec::new();
        let mut next = 0;
        let built = configuration(tree, &mut |name| {
            started.push(name);
            next += 1;
            next
        });
        assert_eq!(started, ["editor", "server", "tests"]);
        let tab = Tab::from_configuration(built).unwrap();
        let Node::Split { axis, ratio, b, .. } = tab.grid.layout() else {
            panic!("a split");
        };
        assert_eq!(*axis, Axis::Vertical, "side by side");
        assert!((ratio - 0.6).abs() < 1e-6);
        let Node::Split { axis, ratio, .. } = b.as_ref() else {
            panic!("a nested split");
        };
        assert_eq!(*axis, Axis::Horizontal, "stacked");
        assert!((ratio - 0.25).abs() < 1e-6);
        assert_eq!(tab.panes().collect::<Vec<_>>().len(), 3);
    }

    #[test]
    fn tiny_shares_keep_a_usable_pane() {
        let tree = Tree::Split {
            direction: Direction::Down,
            ratio: 0.001,
            first: Box::new(Tree::Pane(1)),
            second: Box::new(Tree::Pane(2)),
        };
        let Configuration::Split { ratio, .. } = configuration(tree, &mut |id| id) else {
            panic!("a split");
        };
        assert!((ratio - 0.05).abs() < 1e-6, "{ratio}");
    }
}
