//! Windows, their tabs and the split layout inside each tab.

use iced::widget::pane_grid::{self, Axis, Direction};
use iced::{Size, window};

use crate::pane::PaneId;

pub struct Tab {
    pub grid: pane_grid::State<PaneId>,
    pub focus: pane_grid::Pane,
}

impl Tab {
    pub fn new(pane: PaneId) -> Self {
        let (grid, focus) = pane_grid::State::new(pane);
        Self { grid, focus }
    }

    pub fn from_configuration(configuration: pane_grid::Configuration<PaneId>) -> Option<Self> {
        let grid = pane_grid::State::with_configuration(configuration);
        let focus = *grid.iter().next()?.0;
        Some(Self { grid, focus })
    }

    pub fn focused_pane(&self) -> Option<PaneId> {
        self.grid.get(self.focus).copied()
    }

    pub fn panes(&self) -> impl Iterator<Item = PaneId> + '_ {
        self.grid.iter().map(|(_, id)| *id)
    }

    pub fn split(&mut self, axis: Axis, pane: PaneId) -> Option<pane_grid::Pane> {
        let (created, _) = self.grid.split(axis, self.focus, pane)?;
        self.grid.restore();
        self.focus = created;
        Some(created)
    }

    /// Removes a pane; returns false when it was the last one and the tab should close.
    pub fn remove(&mut self, pane: PaneId) -> bool {
        let Some(handle) = self.handle_of(pane) else {
            return true;
        };
        if self.grid.len() == 1 {
            return false;
        }
        if let Some((_, sibling)) = self.grid.close(handle)
            && self.focus == handle
        {
            self.focus = sibling;
        }
        true
    }

    pub fn handle_of(&self, pane: PaneId) -> Option<pane_grid::Pane> {
        self.grid
            .iter()
            .find(|(_, id)| **id == pane)
            .map(|(handle, _)| *handle)
    }

    pub fn focus_towards(&mut self, direction: Direction) {
        if let Some(next) = self.grid.adjacent(self.focus, direction) {
            self.focus = next;
        }
    }

    /// Moves the divider nearest the focused pane, on the axis the direction implies.
    pub fn nudge_divider(&mut self, direction: Direction) {
        let (axis, step) = match direction {
            Direction::Left => (Axis::Vertical, -RESIZE_STEP),
            Direction::Right => (Axis::Vertical, RESIZE_STEP),
            Direction::Up => (Axis::Horizontal, -RESIZE_STEP),
            Direction::Down => (Axis::Horizontal, RESIZE_STEP),
        };
        if let Some((split, ratio)) = nearest_split(self.grid.layout(), self.focus, axis) {
            self.grid.resize(split, (ratio + step).clamp(0.1, 0.9));
        }
    }

    /// Takes a pane out of this tab without ending it; false when it is the only pane.
    pub fn detach_pane(&mut self, pane: PaneId) -> bool {
        self.grid.len() > 1 && self.remove(pane)
    }

    pub fn toggle_zoom(&mut self) {
        if self.grid.maximized().is_some() {
            self.grid.restore();
        } else if self.grid.len() > 1 {
            self.grid.maximize(self.focus);
        }
    }
}

pub struct WindowState {
    pub tabs: Vec<Tab>,
    pub active: usize,
    pub scale: f32,
    pub focused: bool,
    pub size: Size,
    pub cell: Size,
    /// Content extends under the macOS title bar, so this much stays clear at the top.
    pub titlebar: f32,
}

/// The usual macOS title bar height, until the window reports its own.
const DEFAULT_TITLEBAR: f32 = if cfg!(target_os = "macos") { 28.0 } else { 0.0 };

impl WindowState {
    pub fn new() -> Self {
        Self {
            tabs: Vec::new(),
            active: 0,
            scale: 1.0,
            focused: true,
            size: Size::new(960.0, 640.0),
            cell: Size::new(8.0, 16.0),
            titlebar: DEFAULT_TITLEBAR,
        }
    }

    pub fn active_tab(&self) -> Option<&Tab> {
        self.tabs.get(self.active)
    }

    pub fn active_tab_mut(&mut self) -> Option<&mut Tab> {
        self.tabs.get_mut(self.active)
    }

    pub fn focused_pane(&self) -> Option<PaneId> {
        self.active_tab().and_then(Tab::focused_pane)
    }

    pub fn panes(&self) -> impl Iterator<Item = PaneId> + '_ {
        self.tabs.iter().flat_map(Tab::panes)
    }

    pub fn locate(&self, pane: PaneId) -> Option<usize> {
        self.tabs
            .iter()
            .position(|tab| tab.handle_of(pane).is_some())
    }

    pub fn add_tab(&mut self, pane: PaneId) {
        let at = (self.active + 1).min(self.tabs.len());
        self.tabs.insert(at, Tab::new(pane));
        self.active = at;
    }

    pub fn close_tab(&mut self, index: usize) -> Option<Tab> {
        (index < self.tabs.len()).then(|| {
            let tab = self.tabs.remove(index);
            if self.active >= self.tabs.len() {
                self.active = self.tabs.len().saturating_sub(1);
            } else if index < self.active {
                self.active -= 1;
            }
            tab
        })
    }

    pub fn select(&mut self, index: usize) {
        if index < self.tabs.len() {
            self.active = index;
        }
    }

    pub fn cycle(&mut self, forward: bool) {
        let count = self.tabs.len();
        if count > 1 {
            self.active = if forward {
                (self.active + 1) % count
            } else {
                (self.active + count - 1) % count
            };
        }
    }
}

const RESIZE_STEP: f32 = 0.05;

fn nearest_split(
    node: &pane_grid::Node,
    target: pane_grid::Pane,
    axis: Axis,
) -> Option<(pane_grid::Split, f32)> {
    let pane_grid::Node::Split {
        id,
        axis: split_axis,
        ratio,
        a,
        b,
    } = node
    else {
        return None;
    };
    let inner = [a, b]
        .into_iter()
        .filter(|child| child.pane_handles().contains(&target))
        .find_map(|child| nearest_split(child, target, axis));
    inner.or_else(|| {
        (*split_axis == axis && node.pane_handles().contains(&target)).then_some((*id, *ratio))
    })
}

trait PaneHandles {
    fn pane_handles(&self) -> Vec<pane_grid::Pane>;
}

impl PaneHandles for pane_grid::Node {
    fn pane_handles(&self) -> Vec<pane_grid::Pane> {
        match self {
            pane_grid::Node::Pane(pane) => vec![*pane],
            pane_grid::Node::Split { a, b, .. } => [a.pane_handles(), b.pane_handles()].concat(),
        }
    }
}

pub fn axis_for_split_right() -> Axis {
    Axis::Vertical
}

pub fn axis_for_split_down() -> Axis {
    Axis::Horizontal
}

pub fn find_window<'a>(
    windows: impl Iterator<Item = (&'a window::Id, &'a WindowState)>,
    pane: PaneId,
) -> Option<(window::Id, usize)> {
    windows
        .into_iter()
        .find_map(|(id, state)| state.locate(pane).map(|tab| (*id, tab)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splitting_focuses_the_new_pane_and_closing_refocuses_a_sibling() {
        let mut tab = Tab::new(1);
        tab.split(axis_for_split_right(), 2).unwrap();
        assert_eq!(tab.focused_pane(), Some(2));
        assert!(tab.remove(2));
        assert_eq!(tab.focused_pane(), Some(1));
        assert!(!tab.remove(1), "the last pane closes its tab");
    }

    #[test]
    fn keyboard_resizing_moves_the_nearest_divider() {
        let mut tab = Tab::new(1);
        tab.split(axis_for_split_right(), 2).unwrap();
        let before = nearest_split(tab.grid.layout(), tab.focus, Axis::Vertical)
            .unwrap()
            .1;
        tab.nudge_divider(Direction::Right);
        let after = nearest_split(tab.grid.layout(), tab.focus, Axis::Vertical)
            .unwrap()
            .1;
        assert!((after - before - RESIZE_STEP).abs() < f32::EPSILON);
        tab.nudge_divider(Direction::Up);
        assert!(nearest_split(tab.grid.layout(), tab.focus, Axis::Horizontal).is_none());
    }

    #[test]
    fn a_lone_pane_cannot_be_detached_from_its_tab() {
        let mut tab = Tab::new(1);
        assert!(!tab.detach_pane(1));
        tab.split(axis_for_split_down(), 2).unwrap();
        assert!(tab.detach_pane(2));
        assert_eq!(tab.grid.len(), 1);
    }

    #[test]
    fn closing_tabs_keeps_a_valid_selection() {
        let mut window = WindowState::new();
        window.add_tab(1);
        window.add_tab(2);
        window.add_tab(3);
        assert_eq!(window.active, 2);
        window.close_tab(2);
        assert_eq!(window.active, 1);
        window.close_tab(0);
        assert_eq!(window.active, 0);
        assert_eq!(window.focused_pane(), Some(2));
    }

    #[test]
    fn cycling_wraps_around() {
        let mut window = WindowState::new();
        window.add_tab(1);
        window.add_tab(2);
        window.cycle(true);
        assert_eq!(window.active, 0);
        window.cycle(false);
        assert_eq!(window.active, 1);
    }
}
